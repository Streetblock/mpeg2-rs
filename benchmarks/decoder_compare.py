"""Compare decoder CPU cost over two passes per process on Linux."""

import argparse
import hashlib
from pathlib import Path
import resource
from statistics import mean, median
import subprocess
import time


def digest(directory, source):
    # Use the standalone example only for the untimed full-stream comparison.
    with source.open("rb") as stream, subprocess.Popen(
        [directory / "examples" / "decode"], stdin=stream, stdout=subprocess.PIPE
    ) as proc:
        result = hashlib.file_digest(proc.stdout, "sha256").digest()
        if proc.wait():
            raise RuntimeError(f"decode failed in {directory}")
        return result


def ticks():
    # Ignore guest and guest_nice, already included in user and nice.
    return {name: list(map(int, fields[:8]))
            for name, *fields in map(str.split, Path("/proc/stat").read_text().splitlines())
            if name.startswith("cpu")}


def load(before, after, key):
    delta = [y - x for x, y in zip(before[key], after[key])]
    # Reject windows with no CPU ticks, too short to measure utilisation.
    return 100 * (1 - delta[3] / sum(delta)) if sum(delta) > 0 else 100


class Monitor:
    def __init__(self, cpu, minimum):
        self.cpu = cpu
        self.minimum = minimum
        root = Path(f"/sys/devices/system/cpu/cpu{cpu}")
        self.clock = root / "cpufreq/scaling_cur_freq"
        self.siblings = set()
        for item in (root / "topology/thread_siblings_list").read_text().split(","):
            bounds = item.split("-")
            self.siblings.update(range(int(bounds[0]), int(bounds[-1]) + 1))
        self.siblings.discard(cpu)

    def wait_idle(self):
        before = ticks()
        for _ in range(240):
            time.sleep(0.5)
            after = ticks()
            if load(before, after, "cpu") <= 20 and all(
                load(before, after, f"cpu{i}") <= 15 for i in self.siblings | {self.cpu}
            ):
                return
            before = after
        raise TimeoutError(f"CPU {self.cpu} or system still busy after two minutes")

    def sample(self, proc):
        before = ticks()
        mhz = []
        while proc.poll() is None:
            mhz.append(int(self.clock.read_text()) / 1000)
            time.sleep(0.01)
        after = ticks()
        system = load(before, after, "cpu")
        sibling = max((load(before, after, f"cpu{i}") for i in self.siblings), default=0)
        # Discard the first and last readings to avoid sampling an idle core.
        if len(mhz) < 3 and proc.returncode == 0:
            raise ValueError("too few clock readings for --steady, use a longer stream")
        return mean(mhz[1:-1] or [0]), system, sibling

    def stable(self, pair):
        low, high = sorted(x[0] for x in pair)
        return (low >= self.minimum and high <= 1.015 * low
                and all(system <= 25 and sibling <= 10 for _, system, sibling in pair))


def measure(build, source, pictures, monitor):
    cmd = [build / "decoder", source, str(pictures)]
    if monitor:
        cmd = ["taskset", "-c", str(monitor.cpu), *cmd]
    start = resource.getrusage(resource.RUSAGE_CHILDREN)
    with subprocess.Popen(cmd, stdout=subprocess.PIPE) as proc:
        conditions = monitor.sample(proc) if monitor else None
        output = proc.stdout.read()
        if proc.wait():
            raise RuntimeError(f"decoder failed in {build}")
        frames = int(output)
    end = resource.getrusage(resource.RUSAGE_CHILDREN)
    seconds = end.ru_utime + end.ru_stime - start.ru_utime - start.ru_stime
    return frames, seconds, conditions


def compare(source, builds, pictures, rounds, monitor):
    if digest(builds[0], source) != digest(builds[1], source):
        raise ValueError(f"{source}: decoded I420 data differ")
    samples = [[], []]
    frames = None
    attempts = 0
    accepted = []
    warmup = bool(monitor)
    while len(accepted) < rounds:
        if attempts >= rounds * 5:
            raise RuntimeError(f"{source}: only {len(accepted)} stable pairs in {attempts} attempts")
        if warmup:
            monitor.wait_idle()
            measure(builds[len(accepted) % 2], source, pictures, monitor)
        attempts += 1
        pair = [None, None]
        for j in ((0, 1) if len(accepted) % 2 == 0 else (1, 0)):
            count, elapsed, conditions = measure(builds[j], source, pictures, monitor)
            if count <= 0 or (frames is not None and count != frames):
                raise ValueError(f"{source}: inconsistent picture count")
            frames = count
            pair[j] = (1e6 * elapsed / count, conditions)
        readings = [item[1] for item in pair]
        if monitor and not monitor.stable(readings):
            warmup = True
            continue
        warmup = False
        accepted.append(readings)
        for series, (cost, _) in zip(samples, pair):
            series.append(cost)
    delta = [100 * (b / a - 1) for a, b in zip(*samples)]
    change = median(delta)
    mad = median(abs(x - change) for x in delta)
    print(f"{source}: I420 matches, 2 × {frames // 2} pictures, {rounds} pairs, "
          f"{median(samples[0]):.2f} -> {median(samples[1]):.2f} CPU us/frame, "
          f"paired {change:+.2f}%, MAD {mad:.2f} pp, faster {sum(x < 0 for x in delta)}/{rounds}",
          flush=True)
    if monitor:
        clock, system, sibling = zip(*(item for pair in accepted for item in pair))
        print(f"  CPU {monitor.cpu}, {attempts - rounds} pairs retried, "
              f"mean {mean(clock):.0f} MHz, system {mean(system):.1f}%, "
              f"busiest sibling {mean(sibling):.1f}%", flush=True)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("baseline", type=Path)
    parser.add_argument("candidate", type=Path)
    parser.add_argument("streams", type=Path, nargs="+")
    parser.add_argument("--pictures", type=int, default=0, help="first N pictures, 0 for all")
    parser.add_argument("--rounds", type=int, default=14)
    parser.add_argument("--steady", type=int, nargs=2, metavar=("CPU", "MIN_MHZ"),
                        help="pin workers and retry pairs under load or at differing frequencies")
    args = parser.parse_args()
    if args.rounds <= 0 or args.rounds % 2 or args.pictures < 0:
        parser.error("use an even positive number of rounds and a nonnegative picture count")
    if args.steady and (args.steady[0] < 0 or args.steady[1] <= 0):
        parser.error("use a nonnegative CPU number and a positive minimum frequency")
    monitor = Monitor(*args.steady) if args.steady else None
    for path in args.streams:
        compare(path, [args.baseline.resolve(), args.candidate.resolve()],
                args.pictures, args.rounds, monitor)
