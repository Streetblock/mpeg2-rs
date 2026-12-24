# MPEG-2 Video im Main Profile @ Main Level

**Stand 24. Dezember 2026, Decoder aus M5d (`a5c1356`). Die Abnahme ist offen.**
[H.262, Abschnitte 8.1 und 8.6, Tabelle 8-15](https://www.itu.int/rec/dologin_pub.asp?id=T-REC-H.262-201202-T%21Amd4%21PDF-E&lang=e&type=items#page=132)
fordert auch MP@LL, SP@ML und MPEG-1-Kompatibilität. Zwei selbst erzeugte
MPEG-1-Ströme belegen eine Lücke. Unser Parser lehnt sowohl einen
„constrained parameters“-Strom mit I/P/B-Bildern als auch eine reine
D-Bild-Folge bereits am ersten Bild ab. OxideAV 0.0.15 und der
MSSG-Referenzdecoder liefern alle vier bzw. zwei Bilder mit den erwarteten
Y-, Cb- und Cr-Werten. D-Bilder gehören ausschließlich zum MPEG-1-Pfad.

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
| Regulär | 36 von 43 | 1.185 | 36 von 36 | 33 von 36 |
| Zusätzliche Grenzfälle | 2 von 5 | 130 | 2 von 2 | 2 von 2 |

Die lokalen Vergleichsgrenzen sind ein maximaler absoluter Fehler von
3 Stufen und eine mittlere absolute Abweichung (MAE) von höchstens 0,10
je Ebene **jedes** Bildes. Sie dienen der Fehlersuche. Maßgeblich für die
Abnahme bleiben die jeweils anwendbaren Verfahren und Grenzen der Norm.
Der MSSG-Decoder lief mit Referenz-IDCT und Vollbildausgabe (`-r -f`).
Sein größter Abstand zu Rust betrug eine Stufe, die größte MAE im regulären
Satz 0,00020292. Die zusätzliche Option `-c5` lieferte keinen Prüfbericht.

Drei reguläre Fälle überschreiten nur beim Vergleich mit
GStreamer 1.28.2 und `avdec_mpeg2video` die lokalen Grenzen. Die Maxima
für Einzelfehler und MAE können aus verschiedenen Bildern stammen.

| Fall | Max. Fehler gegen libav | Max. MAE gegen libav | Max. Fehler gegen MSSG | Max. MAE gegen MSSG |
| --- | ---: | ---: | ---: | ---: |
| ATT Mismatch | 4 | 0,56933594 | 0 | 0 |
| TCELA 9 | 3 | 0,21642650 | 1 | 0,00019676 |
| Teracom VLC4 | 255 | 0,03783275 | 1 | 0,00002411 |

Die zehn Ablehnungen erfolgten vor dem ersten Bild. GStreamers
`mpegvideoparse` erkennt sechs reguläre Fälle (CompCore, beide MEI-16,
TCELA 16, 18 und 19) und drei zusätzliche als MPEG-1. Die Zuordnung allein
sagt nichts darüber aus, ob jeder Strom die erforderlichen MPEG-1-Grenzen
einhält. Beim siebten regulären Fall LEP 11 signalisiert der Sequenzheader
einen für H.262 reservierten Seitenverhältniscode. Vor einer Änderung der
Parserregeln ist das vorgesehene Verhalten für diesen Fall zu klären.

## Eigene Prüfungen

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
Der letzte Befehl meldet die beiden bekannten MPEG-1-Fehler mit Exitcode 1.

```sh
cargo test --locked --all-features --test mpml
cargo test --locked --all-features --lib video::decoder::transform -- --nocapture
cargo test --locked --release --manifest-path benchmarks/Cargo.toml --example mpml
cargo run --locked --release --manifest-path benchmarks/Cargo.toml --example mpeg1_conformance
```

Der [Serienlauf](mpml.py) verwendet ausschließlich bereits lokal vorliegende
Dateien. Testmaterial und externe Referenzprogramme gehören außerhalb des
Repos. Vor der Nutzung die jeweiligen Lizenzbedingungen prüfen. Für den
libav-Lauf werden Python 3, GStreamer, `mpegvideoparse` und `avdec_mpeg2video`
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
