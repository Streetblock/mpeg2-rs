# MPEG-2 Video im Main Profile @ Main Level

**Stand 24. Dezember 2026, M5e. Die Abnahme ist offen.**
[H.262, Abschnitte 8.1 und 8.6, Tabelle 8-15](https://www.itu.int/rec/dologin_pub.asp?id=T-REC-H.262-201202-T%21Amd4%21PDF-E&lang=e&type=items#page=132)
fordert auch MP@LL, SP@ML und MPEG-1-Kompatibilität. Unter M5d
(`a5c1356`) scheiterten beide [eigenen MPEG-1-Proben](../tests/pictures/mpeg1.rs)
am ersten Bild. M5e liefert alle vier I/P/B- und zwei D-Bilder mit den
erwarteten Y-, Cb- und Cr-Werten in Präsentationsreihenfolge. OxideAV
0.0.15 bestätigt die Sollwerte separat. Die D-Bilder nutzen MPEG-1-Syntax.

## Prüfmaterial und Lizenzen

Für Tests im Repository und in CI verwenden wir selbst geschriebene
Vektoren und zur Laufzeit erzeugte Bilder. Die [lokalen Referenztests](../tests/mpeg1_reference.rs)
nutzen [GStreamers Testbildgenerator](https://gstreamer.freedesktop.org/documentation/videotestsrc/index.html).
ISO-Dateien, der externe Verifier und decodierte Bilddaten bleiben
außerhalb des Repositories und der CI. Es gibt keinen automatischen Download.
Die Lizenz des Rust-Codes erstreckt sich nicht auf fremdes Filmmaterial.

Ein separater lokaler Versuch verwendete vier Sekunden aus der reinen
Videospur von *Big Buck Bunny*. © 2008 Blender Foundation /
[www.bigbuckbunny.org](https://peach.blender.org/about/),
[CC BY 3.0](https://creativecommons.org/licenses/by/3.0/).
Quelle war der [DASH-IF-Beispielstream](https://dashif.org/dash.js/) mit
`bbb_30fps_640x360_1000k`, Initialisierung und Segment 15. Wir haben die
120 Bilder ohne Ton mit 30 Bildern/s neu codiert. Der MPEG-1-Lauf
verwendete außerdem eine Skalierung. Verglichen wurde die Rust-Ausgabe
mit libav auf demselben neu codierten Strom.

| Format | Encoder | Auflösung | I/P/B | Max. Fehler | Größte MAE je Bildebene |
| --- | --- | --- | --- | ---: | ---: |
| MPEG-1 | mpeg2enc | 320 × 180 | 8/33/79 | 2 | 0,02713542 |
| MPEG-2 | avenc_mpeg2video | 640 × 360 | 9/32/79 | 3 | 0,03049913 |

Dieser Filmtest deckt Bewegung und Texturen ab. Für gezielte Syntaxfälle
wie D-Bilder, fehlerhafte Marker oder grenzwertige Bewegungsvektoren
brauchen wir die eigenen [Rekonstruktionstests](../tests/mpeg1.rs).

## Vergleich der Referenzausgaben

Die [Video-Beilage zu ISO/IEC 13818-4:2004](https://standards.iso.org/ittf/PubliclyAvailableStandards/ISO_IEC_13818-4_2004_Conformance_Testing/Video/)
enthält unter `bitstreams/main-profile` 43 reguläre Ströme und fünf gesonderte
Fälle unter `twilight_zone`. Die 43 regulären Archive stimmen auch mit den
Prüfsummen im [Fluster-Verzeichnis](https://github.com/fluendo/fluster/blob/4deabd8d4c7dbce0d02c0995bda4597211c1b8aa/test_suites/mpeg2v/MPEG2_VIDEO-MAIN.json)
überein. Beide Läufe verwendeten dieselben 48 entpackten Ströme, geprüft
über SHA-256. Der Vergleich umfasst die Präsentationsreihenfolge und
alle sichtbaren Samples der drei Ebenen. Ein fehlendes Halbbild, eine
abweichende Ausgabelänge oder übersprungene Bilder führen zum Fehler.

| Eingaben | Vollständig decodiert | Ausgabebilder | Innerhalb der eigenen Grenzen gegen MSSG | Gegen libav |
| --- | ---: | ---: | ---: | ---: |
| Regulär | 42 von 43 | 1.472 | 42 von 42 | 38 von 41 |
| Zusätzliche Grenzfälle | 5 von 5 | 176 | 4 von 4 | 3 von 4 |

Unter M5d ließen sich 36 reguläre Ströme mit 1.185 Bildern und zwei
Grenzfälle mit 130 Bildern decodieren. M5e decodiert alle sechs zusätzlichen
regulären MPEG-1-Ströme. Für die reinen D-Bilder von TCELA 18 lieferte
libav keine brauchbare Ausgabe. Der fünfte Grenzfall ergab ein Bild,
signalisiert aber keine eingeschränkten Parameter. Der Prüfer meldete
dies separat und führte für diesen Fall keinen Pixelvergleich aus. Bei
TCELA 11v2 überschritt der libav-Vergleich die lokalen Grenzen.

Die lokalen Vergleichsgrenzen sind ein maximaler absoluter Fehler von
3 Stufen und eine mittlere absolute Abweichung (MAE) von höchstens 0,10
je Ebene **jedes** Bildes. Sie dienen der Fehlersuche. Maßgeblich für die
Abnahme bleiben die jeweils anwendbaren Verfahren und Grenzen der Norm.
Der MSSG-Decoder lief mit Referenz-IDCT und Vollbildausgabe (`-r -f`).
Sein größter Abstand zu Rust betrug eine Stufe, die größte MAE im regulären
Satz 0,00173950. Die zusätzliche Option `-c5` lieferte keinen Prüfbericht.

Drei reguläre Fälle überschreiten nur beim Vergleich mit
GStreamer 1.28.2 und `avdec_mpegvideo` die lokalen Grenzen. Die Maxima
für Einzelfehler und MAE können aus verschiedenen Bildern stammen.

| Fall | Max. Fehler gegen libav | Max. MAE gegen libav | Max. Fehler gegen MSSG | Max. MAE gegen MSSG |
| --- | ---: | ---: | ---: | ---: |
| ATT Mismatch | 4 | 0,56933594 | 0 | 0 |
| TCELA 9 | 3 | 0,21642650 | 1 | 0,00019676 |
| Teracom VLC4 | 255 | 0,03783275 | 1 | 0,00002411 |

LEP 11 ist der einzige noch abgelehnte reguläre Fall. Er signalisiert
einen für H.262 reservierten Seitenverhältniscode. Ob der Test eine
fehlertolerante Auswertung erwartet, ist offen. Für die MPEG-1-Fälle
verwendet der Parser eine eigene Tabelle. Die Prüfung für MPEG-2 bleibt
strikt. Bei wiederholten MPEG-1-Sequenz- und Gruppenheadern vor einem
P-Bild toleriert der Decoder die Fortsetzung nur mit kompatiblem,
unbeschädigtem Anker und intakter Verbindung. Bei zufälligem Einstieg,
Referenzverlust und `broken_link` scheitert die Prädiktion wie vorgesehen.

## Eigene Prüfungen

- Bei zwei neu erzeugten MPEG-1-Strömen stimmen 120 Bildeinheiten
  bytegenau mit `mpegvideoparse` überein. Gegenüber libav lag die größte
  Abweichung bei zwei Stufen und die größte Ebenen-MAE bei 0,059783.
  Der [TS-Vergleich](../gstreamer/tests/reference.rs) prüft 50 weitere
  Bilder samt Präsentationszeitstempeln. Die [Plugin-Tests](../gstreamer/tests/mpeg1.rs)
  prüfen zusätzlich D-Bilder, Formatwechsel, Latenz und Chromaposition.
- [45 Kombinationen](../tests/mpml.rs) aus drei Profil-/Levelangaben,
  fünf Bildraten und Vollbildern bzw. beiden Halbbildreihenfolgen ergeben
  200 codierte Einheiten und 120 Ausgabebilder. Die Tests prüfen unter
  anderem 720 × 576, 720 × 480 und 352 × 288, DC-Genauigkeiten, Grenzwerte
  für `f_code`, horizontale und vertikale Bewegung sowie die Anzeigereihenfolge.
  Alle sichtbaren Samples stimmten im zusätzlichen libav-Lauf exakt überein.
- Die [IDCT-Tests](../src/video/decoder/transform.rs) decken alle 4.096
  DC-Werte mit Mismatch-Korrektur und 60.000 Blöcke gegen eine unabhängige
  Gleitkommarechnung ab. Der größte Fehler betrug eine Stufe. Die Statistik
  orientiert sich an [H.263 (1996), Anhang A](https://www.itu.int/rec/dologin_pub.asp?id=T-REC-H.263-199603-S%21%21PDF-E&lang=e&type=items#page=32).
  Der vollständige Nachweis gemäß H.262 Anhang A und IEEE 1180 steht aus.
- Die [Headerprüfung](examples/mpml/headers.rs) prüft ausgewählte Grenzen
  der Signalisierung. Die tatsächliche VBV-Belegung und Dauerlast sind offen.
  Rohe Elementarströme liefern keine Transportzeitstempel. Dafür gibt es
  separate [GStreamer-Tests](../gstreamer/tests/reference.rs).
- Bei einem eigenen 32 × 16-Test mit zwei P-Bildern, die nacheinander
  jeweils eine Bildhälfte intra codieren, meldete der Decoder nach Einstieg
  ohne vorheriges I-Bild zweimal `MissingReference`. Die Wiederaufnahme nach
  schrittweiser Aktualisierung ist gesondert zu prüfen.

## Lokal wiederholen

Vom Projektstamm aus lassen sich die eigenen Fälle ohne ISO-Material prüfen.
Die externen GStreamer-Vergleiche erzeugen ihre Eingaben bei jedem Lauf neu.

```sh
cargo test --locked --all-features --test mpml --test mpeg1
cargo test --locked --all-features --test mpeg1_reference -- --ignored
cargo test --locked -p gst-plugin-mpeg2rs --test mpeg1
cargo test --locked --all-features --lib video::decoder::transform -- --nocapture
cargo test --locked --release --manifest-path benchmarks/Cargo.toml --example mpml
cargo run --locked --release --manifest-path benchmarks/Cargo.toml --example mpeg1_conformance
```

### Optionaler lokaler Filmtest

`CLIP` bezeichnet einen bereits lokal vorhandenen, zur Verarbeitung
freigegebenen MP4-Videoausschnitt mit einer einzelnen H.264-Videospur,
640 × 360 und 30 Bildern/s. Die Ergebnisse bleiben im temporären Verzeichnis.
Die folgenden Befehle verwenden GStreamer 1.28.2 und Bash.

```sh
set -e
cargo build --manifest-path benchmarks/Cargo.toml --release --locked --example mpml
work=$(mktemp -d)
gst-launch-1.0 -q filesrc location="$CLIP" ! qtdemux ! h264parse ! avdec_h264 max-threads=1 ! \
  videoconvert ! video/x-raw,format=I420 ! filesink location="$work/raw.i420"
compare_video_clip() {
  local output=$1
  shift
  gst-launch-1.0 -q filesrc location="$work/raw.i420" ! \
    rawvideoparse format=i420 width=640 height=360 framerate=30/1 ! \
    "$@" ! filesink location="$output"
  gst-launch-1.0 -q filesrc location="$output" ! mpegvideoparse ! avdec_mpegvideo max-threads=1 ! \
    video/x-raw,format=I420 ! filesink location="$work/ref.i420"
  benchmarks/target/release/examples/mpml "$output" "$work/ref.i420" 3 0.10
}
compare_video_clip "$work/test.m1v" videoscale add-borders=false ! \
  video/x-raw,width=320,height=180,pixel-aspect-ratio=1/1 ! mpeg2enc format=0 aspect=1 \
  bitrate=1050 b-per-refframe=2 interlace-mode=0 min-gop-size=15 max-gop-size=15 sequence-header-every-gop=true
compare_video_clip "$work/test.m2v" avenc_mpeg2video bitrate=2500000 maxrate=5000000 bufsize=1835008 max-bframes=2 gop-size=15
```

### Separater lokaler ISO-Vergleich

Der [Serienlauf](mpml.py) verwendet ausschließlich bereits lokal vorliegende
Dateien. Testmaterial und externe Referenzprogramme gehören außerhalb des
Repos. Vor der Nutzung die jeweiligen Lizenzbedingungen prüfen. Für den
libav-Lauf werden Python 3, GStreamer, `mpegvideoparse` und `avdec_mpegvideo`
benötigt. `MAIN_PROFILE` zeigt auf das lokale Verzeichnis mit den Archiven.

```sh
cargo build --locked --release --manifest-path benchmarks/Cargo.toml --example mpml
python3 benchmarks/mpml.py "$MAIN_PROFILE" > "${TMPDIR:-/tmp}/mpml-libav.tsv"
python3 benchmarks/mpml.py "$MAIN_PROFILE" --reference "$ADAPTER" > "${TMPDIR:-/tmp}/mpml-reference.tsv"
```

Der optionale lokale Adapter erhält Eingabe- und Ausgabepfad als zwei
Argumente. Er muss die sichtbaren Bilddaten in Anzeigereihenfolge als dicht
gepacktes I420 schreiben. Für MSSG wurden die Ebenen Y, U und V pro Bild
in dieser Reihenfolge zusammengefügt. Historische Programme isoliert ausführen.
Die TSV-Ausgabe enthält pro Fall den SHA-256-Wert des Elementarstroms, Status
und Messwerte. Fehlende Fälle, Fehler und Grenzüberschreitungen ergeben
Exitcode 1. Die erwarteten Anzahlen ersetzen keinen Prüfsummenabgleich.
Einzelne Dateien prüft das [Rust-Programm](examples/mpml.rs) auch direkt.

```sh
benchmarks/target/release/examples/mpml input.m2v
benchmarks/target/release/examples/mpml input.m2v reference.i420 3 0.10
```

Vor einer Konformitätsaussage bleiben die [maßgebliche H.262-Ausgabe](https://www.itu.int/rec/T-REC-H.262/en)
und die Prüfverfahren einschließlich der anwendbaren Berichtigungen zu
[ISO/IEC 13818-4](https://www.iso.org/standard/40092.html) vollständig abzugleichen.
