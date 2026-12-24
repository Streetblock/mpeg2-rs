//! Inspect transport metadata or extract one elementary PID to stdout.
//! Usage: demux [program [pid]] < input.ts

use mpeg2::ts::{
    SyncEvent, Synchronizer,
    demux::{Demuxer, Event},
};
use std::io::{self, BufWriter, Read, Write};

fn number(value: String) -> Result<u16, std::num::ParseIntError> {
    match value.strip_prefix("0x") {
        Some(hex) => u16::from_str_radix(hex, 16),
        None => value.parse(),
    }
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = std::env::args().skip(1);
    let program = args.next().map(number).transpose()?;
    let extract = args.next().map(number).transpose()?;
    if args.next().is_some() {
        return Err("usage: demux [program [pid]] < input.ts".into());
    }
    let mut input = io::stdin().lock();
    let mut out = BufWriter::new(io::stdout().lock());
    let mut written = false;
    let mut demux = Demuxer::new();
    demux.select_program(program, |_| {});
    let mut sync = Synchronizer::new();
    let mut buf = [0; 16384];
    loop {
        let n = match input.read(&mut buf) {
            Ok(n) => n,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(error) => return Err(error.into()),
        };
        let mut status = Ok(());
        let mut handle = |event: Event<'_>| {
            if status.is_err() {
                return;
            }
            status = match event {
                Event::Issue { pid, reason } => {
                    eprintln!("PID {pid}: {reason:?}");
                    Ok(())
                }
                Event::PesAborted { pid } if extract == Some(pid) => Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "incomplete PES, discard output",
                )),
                Event::Data { pid, bytes } if extract == Some(pid) => {
                    written = true;
                    out.write_all(bytes)
                }
                Event::Pat { programs, .. } if extract.is_none() => {
                    writeln!(out, "PAT {programs:?}")
                }
                Event::Pmt {
                    program, streams, ..
                } if extract.is_none() => writeln!(out, "PMT {program} {streams:?}"),
                Event::PesStart { pid, pts, dts, .. } if extract.is_none() => {
                    writeln!(out, "PES {pid} pts={pts:?} dts={dts:?}")
                }
                Event::Pcr {
                    pid, ticks_27mhz, ..
                } if extract.is_none() => writeln!(out, "PCR {pid} {ticks_27mhz}"),
                _ => Ok(()),
            };
        };
        let process = |event: SyncEvent<'_>| match event {
            SyncEvent::Packet { packet, .. } => demux.push(packet, &mut handle),
            SyncEvent::Skipped { offset, len } => eprintln!("Skipped {len} bytes at {offset}"),
        };
        if n == 0 {
            sync.finish(process);
            demux.finish(handle);
            status?;
            break;
        }
        sync.feed(&buf[..n], process);
        status?;
    }
    out.flush()?;
    if extract.is_some() && !written {
        return Err("no payload for the requested program and PID".into());
    }
    Ok(())
}
