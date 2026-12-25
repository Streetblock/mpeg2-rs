# MPEG-TS und MPEG-2 Video im Vergleich

Stand 25. Dezember 2026. **M3.1** verarbeitet auf diesem Rechner in der
Dateipipeline mit 16 KiB großen Push-Puffern 31 bis 55 % mehr Daten pro
Sekunde als M3 (`74ae898`). Der Vorsprung gegenüber `tsdemux` beträgt bei
dieser Einstellung 5 bis 9 %. Die Ergebnisse hängen von der Puffergröße ab.
Bei der reinen Rust-Verarbeitung ausgerichteter Pakete bleibt
`mpeg2ts-reader` 1,3- bis 1,5-mal so schnell wie unser neuer Blockpfad.

Dieser Workspace hat eine eigene Lockdatei. Die Vergleichsbibliotheken
werden weder ins Plugin noch ins veröffentlichbare Kern-Crate eingebunden.
Die [Befehle zum Wiederholen](#wiederholen) stehen am Ende.
Die [MP@ML-Prüfung](CONFORMANCE.md) dokumentiert die Ergebnisse für
die ISO-Prüfströme und die offenen Anforderungen an den Decoder.

## Messaufbau

Linux x86-64, Core i9-13900H, ein logischer Prozessor (CPU 2), Rust 1.100.1
im Release-Profil, GStreamer 1.28.2. Die Eingaben wurden mit GStreamer erzeugt.
Die Raten in MiB/s beziehen sich beim Demuxer auf TS-Bytes und beim
Videoparser auf die Bytes des Elementarstroms. Es sind lokale
Mediane. Takt, Systemlast, Paketgrößen und TS-Inhalt beeinflussen die Werte.

| Teststrom | TS-Bytes | Video-Bytes | PES | Eigenschaften |
| --- | ---: | ---: | ---: | --- |
| A | 46.455.552 | 45.066.722 | 1.500 | 60 s Bildrauschen, 352 × 288, 25 fps, 6 Mbit/s Zielrate |
| B | 19.407.992 | 18.805.686 | 750 | 30 s SMPTE-Testbild, 720 × 576, 25 fps, B-Bilder, 5 Mbit/s Zielrate |

Beide Eingaben enthalten ein Programm mit einer H.262-Spur. Mehrere
Programme, verschlüsselte oder beschädigte Daten und lange Live-Läufe sind
durch diese Messung nicht abgedeckt.

## M3.1 im Vergleich

### Was wir von mpeg2ts-reader gelernt haben

Die untersuchte Version 0.18.2 wählt den [Filter pro PID-Folge](https://github.com/dholroyd/mpeg2ts-reader/blob/4dc3547056e85d9aeeca4404cff5bc693a4c25b2/src/demultiplex.rs#L621-L673)
und reicht [PES-Fortsetzungen](https://github.com/dholroyd/mpeg2ts-reader/blob/4dc3547056e85d9aeeca4404cff5bc693a4c25b2/src/pes.rs#L88-L151)
direkt an den Verbraucher. Bei A gibt es für Blöcke mit je 87 TS-Paketen
4.618 solche PID-Folgen auf 247.104 Pakete. Die große direkt nach PID
indizierte Filtertabelle hätte bei nur einer Spur wenig Nutzen für uns.

Unser [Demuxer](../src/ts/demux.rs) merkt sich den Spurindex und prüft
ihn zu Beginn jeder Folge gegen die aktuelle PMT. Ohne Transportfehler,
neuen Start, Verschlüsselung oder Adaptionsfeld kann ein Paket mit dem
erwarteten Zähler mitten im PES direkt Daten liefern. Die PES-Restlänge
wird weitergeführt. Vor jeder Ausnahme und am Ende eines Eingabeblocks
sichert der Demuxer das letzte geliehene Paket. So bleibt der exakte
Bytevergleich bei einer möglichen Wiederholung erhalten. Ein neuer
Tabellenstand kann keine veraltete Spur übernehmen.

Der Reader meldet bei einem unerwarteten Zähler einen Kontinuitätsfehler.
Unser Demuxer unterscheidet zusätzlich eine zulässige Wiederholung von
geändertem Inhalt mit gleichem Zähler. Er setzt auch geteilte PES-Header
zusammen und beendet begrenzte PES bei ihrer deklarierten Länge. Unser
[Reader-Adapter](src/reader.rs) benötigt einen vollständigen PES-Header
im ersten Paket und liefert das letzte PES am Dateiende selbst aus.
Welchen Zeitanteil jede dieser zusätzlichen Prüfungen kostet, wurde
nicht einzeln bestimmt.

### Kopien und ausgeführte Instruktionen

In einer separaten instrumentierten Kopie zählten wir Aufrufe der
Paketkopie im Kontinuitätsprüfer und des allgemeinen Verarbeitungspfades
bei 16 KiB pro Eingabe. Die Zeitmessungen liefen ohne diese Zähler.

| Strom | TS-Pakete | Direkte Fortsetzungen | Paketkopien M3 | Paketkopien M3.1 |
| --- | ---: | ---: | ---: | ---: |
| A | 247.104 | 242.894 | 247.104 | 11.242 |
| B | 103.234 | 101.131 | 103.234 | 5.167 |

Die Zahl der Kopien für die Duplikatprüfung sinkt um rund 95 %.
Das Zusammensetzen vollständiger PES für das Plugin benötigt weiterhin
eine Kopie der Nutzdaten. Der [Synchronisierer](../src/ts/sync.rs)
behält bei bestätigten Paketfolgen die Schrittweite und kopiert an
Blockgrenzen zunächst nur bis zum nächsten Sync-Byte.

Callgrind 3.26.0 zählte bei A einschließlich Prozessstart und erzwungenem
Push-Modus 224,0 Mio. Instruktionen für M3, 140,9 Mio. für M3.1 und
204,9 Mio. für `tsdemux`. Die Messung bezieht sich auf den gesamten
`gst-launch-1.0`-Prozess und schließt die Ausgabe an `fakesink` ein.

### Rust-Kern

Der [direkte Vergleich](direct.rs) bindet beide Versionen in denselben
Prozess ein. 15 rotierende Runden mit identischem Verbraucher. Vorab
werden PID, PES-Längen, rohe und erweiterte PTS/DTS gegen M3 geprüft.
Alle Videobytes müssen mit der Ausgabe von `tsdemux` übereinstimmen.

| Eingabe | A in MiB/s | B in MiB/s |
| --- | ---: | ---: |
| M3 `push` | 2.787 | 2.749 |
| M3.1 `push` | 4.614 | 4.565 |
| M3.1 `push_packets` | 5.559 | 5.508 |
| M3 Synchronisierung und `push` | 2.710 | 2.653 |
| M3.1 Synchronisierung und `push` | 3.539 | 3.520 |
| M3.1 `feed` | 5.025 | 5.084 |

Der [Bibliotheksvergleich](src/main.rs) misst die Ausgabe mit den rohen
Zeitstempeln. Durch Verbraucher und Build unterscheiden sich die absoluten
Werte zwischen den beiden Testprogrammen. Vergleiche innerhalb einer Serie.

| Bibliothek mit vollständiger PES-Ausgabe | A in MiB/s | B in MiB/s |
| --- | ---: | ---: |
| mpeg2ts-reader 0.18.2 | 8.027 | 8.236 |
| mpeg2 M3.1 `push_packets` | 5.362 | 5.552 |
| mpeg2 M3.1 `feed` | 4.855 | 5.003 |
| transmux 0.35.4 | 920 | 496 |
| mpeg2ts 0.6.1 | 625 | 638 |

Ein zweiter Durchlauf mit deutlich höheren absoluten Raten ergab
für A und B mit `push_packets` 9.413 und 9.619 MiB/s, mit dem Reader
12.338 und 13.884 MiB/s. Im direkten Vergleich erreichte M3.1 mit
`push_packets` in beiden Serien ungefähr den doppelten Durchsatz von
M3 mit `push`. Bei Eingaben mit Synchronisierung lag der Gewinn von
`feed` gegenüber M3 mit getrenntem Synchronisierer bei 81 bis 92 %.

### GStreamer-Plugin

[32 rotierende Runden](variants.py) mit warmem Dateicache und identischen
16-KiB-Eingabepuffern im Push-Modus, jeweils von PLAYING bis EOS.
Die Vorprüfung vergleicht Videobytes, Puffergrenzen, PTS und DTS.
Der maximale Prozessspeicher ist der Median aus neun separaten Aufrufen
von `gst-launch-1.0` je Element mit derselben Puffergröße.

| Test | M3 | M3.1 | tsdemux |
| --- | ---: | ---: | ---: |
| A in MiB/s | 1.354 | 1.820 | 1.669 |
| B in MiB/s | 1.105 | 1.716 | 1.581 |
| A, maximales RSS in KiB | 11.508 | 11.640 | 11.944 |
| B, maximales RSS in KiB | 11.348 | 11.564 | 11.908 |

Für den zweiten Durchlauf wurde M3 aus `git archive` neu gebaut. Seine
Plugin-Datei war bytegleich mit der ersten. In beiden Serien lag der
maximale Prozessspeicher von M3.1 um 132 bis 216 KiB über dem von M3.

| Wiederholung | M3 | M3.1 | tsdemux |
| --- | ---: | ---: | ---: |
| A in MiB/s | 2.035 | 2.668 | 2.486 |
| B in MiB/s | 2.007 | 2.631 | 2.495 |
| A, maximales RSS in KiB | 11.548 | 11.744 | 11.916 |
| B, maximales RSS in KiB | 11.408 | 11.608 | 11.936 |

[GstHarness](examples/push.rs) ohne Dateizugriff mit je 20 abwechselnden
Läufen zeigt, wie stark die Blockgröße das Ergebnis beeinflusst.

| Bytes pro Puffer | A tsdemux | A M3.1 | B tsdemux | B M3.1 |
| --- | ---: | ---: | ---: | ---: |
| 1.316 | 1.901 | 1.929 | 2.018 | 2.057 |
| 16.356 | 4.149 | 4.358 | 4.589 | 4.586 |
| 16.384 | 3.542 | 4.553 | 3.541 | 4.564 |
| 65.536 | 3.768 | 5.059 | 3.635 | 4.976 |

Bei 1.316 Bytes und bei B mit 16.356 Bytes liegen die Elemente sehr
nah beieinander. Auch ohne erzwungenen Push-Modus erreicht die
Dateipipeline auf A mit angeforderten 16 KiB nahezu Gleichstand
(1.793 MiB/s für M3.1 und 1.801 MiB/s für `tsdemux`). Ein zusätzlicher
Korrektheitstest mit zwei H.262-Spuren und 16.356-Byte-Puffern lieferte
auf beiden Ausgängen bytegleich 16.508.733 und 6.411.809 Videobytes in
M3, M3.1 und `tsdemux`.

## Frühere Messungen an M3 und dem Versuchspatch

Der [Versuchspatch](continuation.patch) dokumentiert einen Zwischenstand
auf `74ae898`. Er enthält noch keine Blockverarbeitung. Die folgenden
Werte stammen aus der ursprünglichen Diagnose bei anderer Systemlast.
Für den direkten Vorher-Nachher-Vergleich gelten die Tabellen oben.

[Dateitest](pipelines.py) mit warmem Dateicache, 15 abwechselnden Durchläufen
je Element, vom Wechsel nach PLAYING bis EOS. Plugin-Laden, Python-Messfühler,
Aufbau und Abbau liegen außerhalb der Zeitmessung. Der frühere M3-Test mit
`gst-launch-1.0` schloss den Prozessstart ein. Seine 946 und 1.073 MiB/s sind
deshalb nicht direkt mit diesen Werten vergleichbar.

| Strom A, Bytes pro Eingangspuffer | tsdemux | rsmpeg2tsdemux M3 |
| --- | ---: | ---: |
| 16.384 angefordert, automatische Betriebsart | 2.671 | 2.067 |
| 1.316, beide Push | 695 | 685 |
| 16.384, beide Push | 2.443 | 1.943 |
| 65.536, beide Push | 2.878 | 2.267 |

Bei automatischer Aushandlung las `tsdemux` im Pull-Modus 2.484 Puffer
mit einem Median von 18.800 Bytes. Unser Element bekam im Push-Modus
2.836 Puffer mit einem Median von 16.384 Bytes. Ein einzelner
`tee pull-mode=never` vor beiden Elementen erzwingt identische Blöcke.
Die Vorprüfung vergleicht alle Nutzdaten, Puffergrenzen, PTS und DTS.

### Wo Zeit verloren geht

- Callgrind 3.26.0 zählte beim ursprünglichen Dateiaufruf mit 16 KiB
  einschließlich Prozessstart 218,8 Mio. Instruktionen für M3 und 151,0 Mio.
  für `tsdemux`. In M3 entfielen unter anderem 18,2 % direkt auf
  `Demuxer::push`, 8,4 % auf `Outputs::handle`, 6,2 % auf die PES-Verarbeitung
  in `push_for_stream` und 5,5 % auf `Counter::check`. Das sind Anteile der
  ausgeführten Instruktionen, keine Zeitanteile.
- Der normale Weg übergibt jedes kleine Nutzdatenfragment durch mehrere
  Funktionen und Ereignisse. Der Versuch verkürzt diesen Weg bei
  Fortsetzungen innerhalb des PES. Die letzte Teilmenge, neue Starts und
  geteilte Header laufen weiterhin durch den gesamten Zustandsautomaten.
  Fehlerprüfung, Kontinuitätskontrolle, Duplikaterkennung und Puffergrenzen
  bleiben aktiv.
- In einer eigenen Serie mit 32 rotierenden Runden auf A und 16.384 Bytes
  im Push-Modus lagen die Mediane bei 2.009 MiB/s für M3, 2.145 mit
  Inlining, 2.402 mit Inlining und kürzerem PES-Pfad und 2.501 für
  `tsdemux`. Das sind rund 20 % mehr Durchsatz gegenüber M3. Der Median
  des maximalen Prozessspeichers in neun separaten Läufen lag bei
  11.520 KiB für M3, 11.496 für den Versuch und 12.032 für `tsdemux`.
  Ein [zweiter Durchlauf](variants.py) mit einem frischen Build des
  Versuchs ergab 1.297, 1.400, 1.550 und 1.615 MiB/s in derselben
  Reihenfolge. Die absoluten Raten schwankten deutlich. Der Versuch lag
  in beiden Reihen rund 20 % vor M3 und 4 % hinter `tsdemux`.
- Die CRC-Routine von [broadcast-common 15.3.0](https://github.com/fishloa/rust-broadcast/blob/main/docs/release-notes/broadcast-common-15.3.0.md)
  war bei den 600 PAT- und 600 PMT-Abschnitten aus A schneller. Für alle
  22.200 Bytes zusammen brauchte sie im isolierten Vergleich rund 12 µs,
  unsere Routine 26 µs. Die Differenz ist im Verhältnis zu rund 22 ms
  Pipelinezeit klein. Die veröffentlichte Beschleunigung der CRC um 80 %
  bei 188 Bytes bezieht sich auf die frühere CRC-Implementierung.

### Nur die Elemente im Speicher

[GstHarness](examples/push.rs) liefert vorbereitete, gleich große Puffer
und ein Byte-Segment. 20 abwechselnde Läufe pro Element, einschließlich
EOS, ohne Dateizugriff. Die Referenz wird für jeden Build neu gemessen.

| Strom, Blockgröße | tsdemux beim M3-Lauf | M3 | tsdemux beim Versuch | Versuch |
| --- | ---: | ---: | ---: | ---: |
| A, 1.316 | 3.306 | 2.518 | 3.153 | 2.965 |
| A, 16.356 | 7.268 | 4.187 | 7.527 | 5.699 |
| A, 16.384 | 5.966 | 4.257 | 5.705 | 6.028 |
| A, 65.536 | 5.829 | 4.592 | 5.903 | 6.506 |
| B, 16.356 | 7.105 | 3.840 | 7.529 | 6.146 |
| B, 16.384 | 5.416 | 3.776 | 5.519 | 5.999 |

16.356 Bytes entsprechen genau 87 TS-Paketen. Schon 28 weitere Bytes
verschieben Paketgrenzen zwischen den Eingabepuffern. Der Versuch liegt
in einigen Fällen vorne. Einen generellen Geschwindigkeitsvorteil belegen
die Daten nicht.

### Rust-Bibliotheken ohne GStreamer auf M3

Der [Rust-Vergleich](src/main.rs) liest aus dem Speicher und prüft vor der
Messung alle Videobytes, PES-Grenzen, PTS und wirksamen DTS. 15 Runden in
wechselnder Reihenfolge. Die Abnehmer bekommen vollständige PES-Nutzdaten.
GStreamer-Puffer, Segmentabbildung und Pad-Kommunikation entfallen.

| Bibliothek bzw. Arbeitsweise | A in MiB/s | B in MiB/s |
| --- | ---: | ---: |
| [mpeg2ts-reader 0.18.2](https://docs.rs/mpeg2ts-reader/0.18.2/) | 10.889 | 12.018 |
| mpeg2 M3, ausgerichtet, Puffer wiederverwendet | 4.491 | 4.490 |
| mpeg2 M3, Synchronisierung, Puffer wiederverwendet | 4.342 | 4.429 |
| mpeg2 M3, Synchronisierung, eigener Puffer pro PES | 4.314 | 4.420 |
| [transmux 0.35.4](https://docs.rs/transmux/0.35.4/transmux/ts_demux/struct.StreamingTsDemux.html) | 1.507 | 784 |
| [mpeg2ts 0.6.1](https://crates.io/crates/mpeg2ts/0.6.1) | 1.077 | 1.110 |

- `mpeg2ts-reader` ist für diese sauberen, ausgerichteten Eingaben besonders
  schnell. Der Adapter setzt genau eine H.262-Spur und im ersten TS-Paket
  vollständige PES-Header voraus. Sein Ergebnis ist kein Plugin-Benchmark.
- `mpeg2ts` liest aus einem Slice über die eigene Read-Schnittstelle.
  Die anderen Adapter verwenden Blöcke von 87 × 188 Bytes.
- `mpeg-ts` allein bildet keine vollständigen PES. Deshalb tritt der
  Demuxer aus `rust-broadcast` mit `mpeg-ts`, `mpeg-pes`, `dvb-si` und
  `broadcast-common` an. Er verarbeitet unter anderem Codec-Konfiguration.
  In B lieferte er für 499 PES explizit DTS = PTS bei fehlendem DTS im
  Bitstrom. Die wirksamen Zeiten waren gleich. Die [Release Notes](https://github.com/fishloa/rust-broadcast/blob/main/docs/release-notes/transmux-0.35.1.md)
  vergleichen mit dem eigenen vorherigen Stand.
- Der externe Test mit [mpeg2-systems 0.1.2](https://crates.io/crates/mpeg2-systems/0.1.2)
  über `Demuxer::parse` ergab bei A mit unserem Adapter 1.499 PES und
  45.036.649 Bytes. Ein zusätzlicher PES-Start gab das letzte PES frei.
  Bei elf vorherigen PES fehlten weiterhin je vier Bytes. Diese Ausgabe
  steht außerhalb der Tabelle. Eine Ursache in der Bibliothek ist damit
  noch nicht nachgewiesen.

## M4 im Vergleich mit mpegvideoparse

Der [Videoparser](../src/video.rs) sucht acht mögliche Startcodepositionen
pro Schritt und überprüft jeden Treffer am Originalpuffer. Der Zustand
belegt hier 160 Bytes. Die Eingabe bleibt beim Aufrufer. Der
[Kernbenchmark](../benches/video.rs) prüft vor der Messung die Anzahl der
Bildstartcodes und die vollständig verbrauchte Eingabe.

| 16 KiB pro Eingabe | A | B |
| --- | ---: | ---: |
| Rust-Kern im Speicher, MiB/s | 7.568 | 2.846 |
| `rsmpeg2videoparse` in GStreamer, MiB/s | 1.905 | 1.315 |
| `mpegvideoparse` in GStreamer, MiB/s | 1.742 | 1.144 |
| Median der paarweisen Durchsatzänderung | +10,0 % | +13,9 % |
| Prozess mit `rsmpeg2videoparse`, maximale RSS in KiB | 11.540 | 11.556 |
| Prozess mit `mpegvideoparse`, maximale RSS in KiB | 12.148 | 11.996 |

Die [Dateipipeline](pipelines.py) erzwingt Push-Betrieb und endet bei
`fakesink`. Vor der Zeitmessung müssen alle 1.500 bzw. 750 Bildgrenzen
übereinstimmen und beide Ausgaben bytegenau der Eingabe entsprechen.
Der Durchsatz ist der Median aus 15 Runden, mit wechselnder Reihenfolge
der Elemente. Die prozentuale Änderung wird für jedes Paar einzeln
berechnet. Die RSS-Werte sind Mediane der Prozessmaxima aus neun
[getrennten Läufen](variants.py). Sie enthalten auch GStreamer und die
Laufzeitbibliotheken. Der Test umfasst weder TS-Demuxing noch Decodierung.
Die Elementarstromdateien enthalten keine PES-Zeitstempel. Diese prüft der
[separate Decodertest](../gstreamer/tests/reference.rs).

### Wo zwischen Parser und Dateipipeline Zeit anfällt

Der [Stufenvergleich](parser_stages.py) verwendet dieselben Elementarströme
und dieselbe erzwungene Push-Richtung wie M4 (`3f4d156`). Eine
Kontrollpipeline lässt den Parser weg und reicht Eingabepuffer durch.
Der [GstHarness-Test](examples/parser_harness.rs) übergibt vorab gefüllte
Puffer aus dem Speicher direkt an das Element. Er misst die Übergabe bis
einschließlich EOS. Jede Messung prüft die Ausgabebytes vorab.

| Median bei 16 KiB, MiB/s | A | B |
| --- | ---: | ---: |
| Rust-Kern auf zusammenhängender Eingabe | 7.568 | 2.846 |
| GstHarness mit `identity` | 27.115 | 28.629 |
| GstHarness mit `rsmpeg2videoparse` | 3.044 | 1.768 |
| GstHarness mit `mpegvideoparse` | 2.676 | 1.453 |
| Dateipipeline ohne Parser | 4.022 | 3.848 |
| Dateipipeline mit `rsmpeg2videoparse` | 1.942 | 1.324 |
| Dateipipeline mit `mpegvideoparse` | 1.789 | 1.132 |

Für A braucht der Kern rund 5,7 ms. Im Harness vergehen 14,1 ms und
in der Dateipipeline 22,1 ms. Die Dateipipeline allein benötigt bei warmem
Cache 10,7 ms für Quelle, Puffer, Weitergabe und Senke. Diese Zeiten sind
nicht additiv. Die Zahl der Ausgabepuffer, ihre Lebensdauer und die
Speicherzugriffe unterscheiden sich zwischen den Messungen.

Ein Callgrind-Lauf für A mit 16 KiB zeigte 133,0 Mio. der 325,1 Mio.
Instruktionen unter `gst_adapter_get_buffer`, darunter Aufrufe von
`gst_buffer_extract`. Auf `Parser::parse` entfielen 91,4 Mio. Instruktionen.
Das sind inklusive Instruktionszahlen samt Prozessstart. Sie erlauben
keine direkte Aufteilung der Laufzeit.

Eine separate Messung gibt beiden Parsern benachbarte Ausschnitte
derselben Speicherregion. Bei 16 KiB zeigte kein Ausgabebild direkt
auf seine ursprüngliche Adresse. Bei 64 KiB waren es bei beiden Parsern
816 von 1.500 bzw. 464 von 750 Bildern. Die Dateipipeline mit dem Rust-Parser
erreichte bei 64 KiB 2.558 bzw. 1.553 MiB/s, bei 1.316 Bytes nur 374 bzw.
361 MiB/s. Die Ergebnisse sprechen für größere Puffer bei Dateien und
für die Vermeidung wiederholter Zusammenführungen. Der Einfluss auf
Live-Latenz und auf den TS-Demuxer mit PES-Puffern bleibt getrennt zu prüfen.

## Videodecoder

### M5a mit ausschließlich I-Bildern

Der [Decodertest](examples/video.rs) vergleicht 150 I-Bilder mit
Bildrauschen bei 352 × 288 und 25 Hz. Dieser eigene Teststrom umfasst
6.068.727 Bytes. Der Median stammt aus sieben Durchläufen auf CPU 6.
Für die Prüfung vor dem Zeitfenster wurden alle 22.809.600 I420-Werte
mit der Ausgabe von libav verglichen.

| Decoder | Bilder/s | Größte absolute Abweichung | PSNR | Prozess-RSS, KiB |
| --- | ---: | ---: | ---: | ---: |
| libav über GstHarness | 1.758 | 0 | Referenz | 64.540 |
| mpeg2, Rust-Kern | 1.256 | 1 | 67,64 dB | 16.904 |
| filmcraft-mpeg2v | 812 | 1 | 67,64 dB | 17.032 |
| oxideav-mpeg12video | 457 | 1 | 68,64 dB | 18.172 |

Der Rust-Kern wich bei 1,12 % der Samples um eine Stufe ab. RSS umfasst
den gesamten Prozess einschließlich Eingabe, Bibliotheken und bei libav
zusätzlich der vorab aufgebauten GStreamer-Puffer. Der Vergleich misst
die jeweiligen Ausgabewege auf Intra-Daten.

### M5b mit I- und P-Bildern

Der [Decodertest](examples/video.rs) verwendet ein horizontal bewegtes
SMPTE-Testbild bei 352 × 288 und 25 Hz. Der Elementarstrom enthält
15 I- und 285 P-Bilder in 3.059.504 Bytes. Alle vier Decoder lieferten
300 Bilder. Für jede Variante liefen drei Prozesse in wechselnder
Reihenfolge auf CPU 6. Die Tabelle zeigt den Median der drei Ergebnisse.
Jeder Prozess misst den Durchsatz über sieben Durchläufe und prüft vorab
alle 45.619.200 sichtbaren I420-Werte gegen libav.

| Decoder | Bilder/s | Größte absolute Abweichung | PSNR | Prozess-RSS, KiB |
| --- | ---: | ---: | ---: | ---: |
| libav über GstHarness | 8.553 | 0 | Referenz | 58.840 |
| mpeg2, Rust-Kern | 6.390 | 3 | 71,30 dB | 14.068 |
| filmcraft-mpeg2v | 2.693 | 3 | 71,30 dB | 14.064 |
| oxideav-mpeg12video | 1.787 | 3 | 71,28 dB | 15.184 |

Die CPU-Auslastung lag bei 99 bis 100 % eines logischen Prozessors.
Der Rust-Kern wich bei 0,48 % der Werte von libav ab. Im separaten
Zeitlauf brauchte `Decoder::decode` pro P-Bild im Median 152 µs
(95. Perzentil 178 µs), pro I-Bild 232 µs (95. Perzentil 242 µs).
Die Zeitmessung beginnt mit einem abgegrenzten Bild im Speicher. Die
Übertragung in einen GStreamer-Ausgabepuffer gehört beim Rust-Kern
nicht dazu. Die beiden Bildpuffer belegen hier zusammen 304.128
Samplebytes. Der Prozess-RSS umfasst auch Eingabedaten und Bibliotheken.

Zur Kontrolle liefen dieselben 150 verrauschten I-Bilder aus M5a mit
dem vorherigen und dem neuen Rust-Decoder je neunmal auf CPU 6.
Der Median lag bei 1.256 bzw. 1.264 Bildern/s, der Spitzen-RSS bei
16.912 bzw. 16.972 KiB. Beide Läufe ergaben dieselbe Anzahl abweichender
Samples, dieselbe maximale Abweichung und dasselbe PSNR. Die kleine
Zeitdifferenz liegt innerhalb üblicher Messschwankungen.

### M5c mit I-, P- und B-Bildern

Der [Decodertest](examples/video.rs) verwendet das bewegte SMPTE-Testbild
aus M5b mit zwei erlaubten B-Bildern zwischen Referenzbildern. Der neue
Strom mit 3.034.207 Bytes enthält 17 I-, 84 P- und 199 B-Bilder. Die erste
GOP ist geschlossen, die übrigen 16 sind offen. Alle vier Decoder liefern
300 Bilder. Der Rust-Kern nutzt `DisplayDecoder` samt abschließendem
`drain()`. Die drei Prozesse je Decoder liefen in wechselnder Reihenfolge
auf CPU 6 mit je sieben Zeitmessungen. Die Tabelle zeigt wie in M5b den
Median der drei Ergebnisse.

| Decoder | Bilder/s | Größte absolute Abweichung | PSNR | Prozess-RSS, KiB |
| --- | ---: | ---: | ---: | ---: |
| libav über GstHarness | 8.534 | 0 | Referenz | 58.964 |
| mpeg2, Rust-Kern | 6.545 | 2 | 72,24 dB | 14.060 |
| filmcraft-mpeg2v | 2.643 | 2 | 72,24 dB | 14.108 |
| oxideav-mpeg12video | 1.848 | 2 | 72,90 dB | 15.256 |

Die CPU-Auslastung lag bei 99 bis 100 % eines logischen Prozessors.
Der Rust-Kern wich bei 0,39 % der 45.619.200 sichtbaren Samplewerte
von libav ab. Im separaten Zeitlauf lagen Median und 95. Perzentil für
`Decoder::decode` bei 239/311 µs für I-, 162/211 µs für P- und 142/183 µs
für B-Bilder. Die Werte messen die Rekonstruktion in Codierreihenfolge.
Die Präsentation verzögert zusätzlich ein Referenzbild. Bei 352 × 288
belegen die drei Bildpuffer zusammen 456.192 Samplebytes.

Auf dem unveränderten I/P-Strom aus M5b lieferte der alte Kern 6.276
Bilder/s und der neue mit Umsortierung 6.237 Bilder/s. Die Differenz
von 0,6 % liegt im Bereich der Messschwankungen. Der Spitzen-RSS lag
bei 14.120 bzw. 14.064 KiB. Anzahl der abweichenden Werte, Maximum und
PSNR blieben gleich.

Ein separater Test mit Transportstrom B (720 × 576) vergleicht die
Rust-Pipeline aus Demuxer, Parser und Decoder mit den drei
GStreamer-Referenzelementen. Beide gaben 750 Bilder aus, darunter
499 B-Bilder. Die größte Abweichung betrug zwei Stufen für Y und
je eine für Cb und Cr. Das PSNR über alle 466.560.000 Werte lag bei
74,09 dB. Diese Ergebnisse gelten für die erzeugten Testströme.

### M5d mit Zeilensprung

Für den [Decodertest](examples/video.rs) erzeugt `interlace` aus 600
zeitlich verschiedenen Vollbildern 300 Bilder mit oberem Halbbild zuerst.
Der Elementarstrom mit 3.038.158 Bytes enthält 17 I-, 84 P- und 199
B-Bilder bei 352 × 288 und 25 Hz. Der Encoder konnte Field-DCT und
Feldprädiktion wählen. Beide Decoder lieferten alle 300 Bilder.

| Decoder | Bilder/s | Größte absolute Abweichung | PSNR | Prozess-RSS, KiB |
| --- | ---: | ---: | ---: | ---: |
| libav über GstHarness | 6.281 | 0 | Referenz | 58.400 |
| mpeg2, Rust-Kern | 4.154 | 2 | 71,47 dB | 14.000 |

Die Werte sind Mediane aus sieben Prozessen je Variante mit je sieben
Zeitmessungen auf CPU 6 in wechselnder Reihenfolge. Die 45.619.200
sichtbaren Samplewerte wurden vor jeder Messreihe verglichen. 0,46 %
wichen von libav ab. Das Zeitfenster enthält die Umsortierung und den
letzten Abruf der ausstehenden Referenz. Die Rust-Messung umfasst keine
Kopie in einen GStreamer-Ausgabepuffer. Dieser Durchsatz gilt für
zeilenversetzt aufgenommene, als Vollbild codierte Bilder. Separat
codierte Halbbilder prüfen die [Referenztests](../tests/interlaced_reference.rs).

Im selben Lauf auf dem unveränderten progressiven M5c-Strom erreichte
M5c (`2dbf063`) 4.104 Bilder/s und M5d 4.044 Bilder/s. Die Prozessmaxima
lagen bei 13.992 und 14.036 KiB. Der Median sank um 1,5 %. Die Einzelwerte
schwankten auf dem Rechner zwischen rund 4.000 und 6.500 Bildern/s, auch
mit dem unveränderten Programm. Ein stabiler Geschwindigkeitsunterschied
lässt sich daraus nicht ableiten. Die Anzahl abweichender Samples, Maximum
und PSNR blieben identisch. Der Decoder verarbeitet Feldvektoren in
einer separaten Funktion. Bei unveränderter Vektorkomponente liest er
nur das einzelne Codebit und spart den Tabellenzugriff.

### M5e mit MPEG-1 und MPEG-2

Der [Decodertest](examples/video.rs) verwendete für MPEG-2 die unveränderten
progressiven und zeilenversetzten Ströme aus M5c und M5d. Die dritte Zeile
verwendet 60 Bilder der selbst erzeugten [MPEG-1-Ballsequenz](../tests/mpeg1_reference.rs)
mit 352 × 288 Pixeln. Die geringere Bildkomplexität und Datenrate erlauben
keinen direkten Geschwindigkeitsvergleich der beiden Formate.

| Datenstrom | M5d Bilder/s | M5e Bilder/s | M5d RSS, KiB | M5e RSS, KiB |
| --- | ---: | ---: | ---: | ---: |
| MPEG-2 progressiv | 3.748 | 3.739 | 13.788 | 14.148 |
| MPEG-2 mit Zeilensprung | 3.764 | 3.771 | 13.792 | 14.180 |
| MPEG-1 progressiv | – | 8.649 | – | 11.276 |

Mediane aus fünf Prozessen mit je sieben Zeitmessungen auf CPU 6 in
wechselnder Reihenfolge. Die Abweichung im MPEG-2-Durchsatz blieb unter
0,3 %. Der Median der Prozessmaxima stieg um 360 bzw. 388 KiB. Der Decoder
verwendet weiterhin höchstens drei Bildpuffer. Die Prozessmessung umfasst
auch Vergleichsdaten und Laufzeitbibliotheken.

Der [Parser](../benches/video.rs) wuchs auf x86-64 von 160 auf 168 Byte.
Auf CPU 2 ergaben fünf abwechselnde Läufe mit 512 synthetischen MPEG-2-Bildern
bei 1.316 Byte je Eingabeblock 4.550 und 4.542 MiB/s, bei 16.384 Byte
5.382 und 5.386 MiB/s. Die [Prüfergebnisse](CONFORMANCE.md) enthalten
zusätzlich die Vergleiche mit libav und einem separat lizenzierten Filmclip.

### M5f mit optionaler Wiedergabe reservierter Seitenverhältnisse

Im direkten Vergleich mit M5e (`65a0d1e`, Linux x86-64, Rust 1.100.1,
`-O`) blieben die Größen von `Parser`, `Decoder` und `DisplayDecoder<()>`
bei 168, 432 und 496 Byte. Die folgende Tabelle zeigt den Median der
gepaarten Durchsatzänderungen aus zwölf Durchläufen mit wechselnder
Reihenfolge. Pro Durchlauf haben wir sieben Zeitmessungen der Wiedergabe
vorab getrennter Bilder auf CPU 6 ausgeführt. Die Prüfsummen blieben gleich.

| Eingabe | M5f strikt gegenüber M5e | M5f mit Wiedergabeoption gegenüber M5e |
| --- | ---: | ---: |
| MPEG-2 progressiv, 300 Bilder | −0,61 % | −0,53 % |
| MPEG-2 mit Zeilensprung, 300 Bilder | −0,70 % | −0,62 % |
| MPEG-1 progressiv, 60 Bilder | −0,34 % | +0,06 % |

Beim synthetischen [Parsertest](../benches/video.rs) beeinflusste die
Speicherausrichtung der Startcodesuche die Messung. Wir haben deshalb
48 Messpaare auf CPU 2 mit je gleicher Ausrichtung ausgewertet. Für
1.316 und 16.384 Byte je Block lag die Änderung gegenüber M5e in beiden
Modi innerhalb der Streuung (−1,62 bis −0,16 %). Die Wiedergabeoption
ließ sich im selben Programm ein- und ausschalten.

### M5g mit schrittweiser Intra-Aktualisierung

Im Vergleich zu M5f (`732e2ae`) veränderte sich der Durchsatz des
`DisplayDecoder` bei kontinuierlicher Wiedergabe um −0,30 % für progressives
MPEG-2, −0,80 % für MPEG-2 mit Zeilensprung und +1,11 % für MPEG-1.
Die Mediane der zwölf paarweisen Änderungen lagen innerhalb der Streuung.
Die Messung verwendete dieselben drei Eingaben und dieselbe Methodik wie
der vorige Abschnitt. Die Bildprüfsummen und die Größen von `Decoder`
(432 Byte) und `DisplayDecoder<()>` (496 Byte) blieben unverändert.

Für den [32 × 16-Kontrollstrom](../tests/pictures/refresh.rs) benötigte
ein Zyklus aus `discard_reference()`, zwei P-Bildern mit je einer neuen
Bildhälfte und einem weiteren Kopierbild im Median 1,08 µs. Gemessen
wurden zwölf Prozesse mit je sieben Durchläufen zu 25.000 Zyklen auf
CPU 6 mit wiederverwendeten Puffern.

Bei der Erholung belegt die [Maske](../src/video/decoder/refresh.rs)
ein Bit pro Y-Sample und ein gemeinsames Bit pro Cb/Cr-Paar. Bei
720 × 576 sind das 64.800 Byte je Maske. Zwei Masken sind gleichzeitig
aktiv. Durch die Rotation können nach wiederholtem Referenzverlust alle
drei Bildpuffer die zusätzliche Kapazität behalten. In der 720 × 576-Probe
waren das zusammen 2.060.640 Byte Pufferkapazität.

### M5h mit optionaler Prüfung der Prädiktionszähler

Für den Vergleich mit M5g (`2001aea`) haben wir die drei Eingaben aus M5f
erneut auf CPU 6 mit Rust 1.100.1 und `-O` decodiert. Die beiden M5h-Modi
liefen im selben Programm mit einer Laufzeitoption. Die Tabelle zeigt
den Median von 18 paarweisen Durchsatzänderungen je Eingabe. Jede der
sechs möglichen Ausführungsreihenfolgen kam dreimal vor. Pro Prozess
verwendeten wir den Median aus sieben Messungen. Die Prüfsummen aller
Bildebenen blieben gleich.

| Eingabe | M5h ohne Prüfung gegenüber M5g | M5h mit Prüfung gegenüber M5g |
| --- | ---: | ---: |
| MPEG-2 progressiv, 300 Bilder | +0,10 % | −0,17 % |
| MPEG-2 mit Zeilensprung, 300 Bilder | +0,74 % | +0,64 % |
| MPEG-1 progressiv, 60 Bilder | +0,50 % | −0,40 % |

Alle Änderungen lagen innerhalb der jeweiligen medianen absoluten
Abweichung. Auf Linux x86-64 wuchs `Decoder` von 432 auf 472 Byte und
`DisplayDecoder<()>` von 496 auf 536 Byte. Nur die aktive Prüfung legt
beim ersten MPEG-2-P-Bild ein Raster mit drei Byte je Makroblock an.
Bei 720 × 576 sind das 45 × 36 × 3 = 4.860 Byte. Die Kapazität bleibt
für die nächsten Bilder erhalten.

### Optionale Messung der Makroblocklängen

Auf denselben drei selbst erzeugten Eingaben haben wir den Stand
`129af03` mit der [Längenmessung](../src/video/decoder/counts.rs)
verglichen. Die Spalten vergleichen jeweils denselben Modus vor und
nach der Änderung. Bei aktiver Prüfung zählte der Ausgangsstand die
Prädiktionen. Der neue Stand ermittelt zusätzlich die Bitlängen.
Auf CPU 6 wechselte die Reihenfolge der vier Varianten. Wir verwendeten
pro Prozess den Median aus sieben Durchläufen und berichten den Median
der zwölf paarweisen Änderungen des Durchsatzes. In Klammern steht
die mediane absolute Abweichung in Prozentpunkten.

| Eingabe | Prüfung aus | Prüfung an |
| --- | ---: | ---: |
| MPEG-2 progressiv, 300 Bilder | +1,85 % (7,36) | −0,07 % (3,54) |
| MPEG-2 mit Zeilensprung, 300 Bilder | −6,89 % (10,73) | −0,10 % (8,17) |
| MPEG-1 progressiv, 60 Bilder | +0,93 % (2,57) | +0,17 % (2,94) |

Die Streuung war in allen sechs Vergleichen größer als die gemessene
Änderung. Beim Zeilensprung wechselte das Vorzeichen gegenüber einem
ersten Lauf mit sechs Paaren. Damit lässt sich weder ein Geschwindigkeitsgewinn
noch ein kleiner Verlust zuverlässig beziffern. Alle Bildprüfsummen blieben
gleich. Auf Linux x86-64 wuchs `Decoder` von 472 auf 488 Byte und
`DisplayDecoder<()>` von 536 auf 552 Byte. Die Längenmessung verwendet
keinen zusätzlichen Heap. Der paarweise Median der Änderung des maximalen
residenten Speichers lag pro Variante zwischen −0,07 % und +0,24 %.

### Bildzeiten und Freigabe am Sequenzende

Für [M5m](CONFORMANCE.md#dynamische-prüfung-der-bildausgabe) haben wir
das Release-Plugin von M5l (`e57fe2b`) und das geänderte Plugin auf
CPU 6 mit denselben drei selbst erzeugten Elementarströmen verglichen.
`filesrc` liefert die Daten über `rsmpeg2videoparse` und
`rsmpeg2videodec` an `fakesink sync=false`. Prozessstart und Dateizugriff
zählen zur Laufzeit. Getrennte Läufe mit `checksumsink` bestätigten
identische Bildprüfsummen für alle 660 Ausgaben.

Die Reihenfolge wechselte innerhalb von zwei Serien zu je 24 Messpaaren
pro Eingabe. Angegeben ist der Median der 48 paarweisen Änderungen.
Die Klammern zeigen die mediane absolute Abweichung in Prozentpunkten.

| Eingabe | Durchsatz | Maximaler residenter Speicher |
| --- | ---: | ---: |
| MPEG-2 progressiv, 300 Bilder | +3,78 % (14,01) | +0,24 % (0,38) |
| MPEG-2 mit Zeilensprung, 300 Bilder | +2,27 % (9,87) | −0,03 % (0,73) |
| MPEG-1 progressiv, 60 Bilder | +7,18 % (14,69) | 0,00 % (0,56) |

Die Systemlast schwankte stark. Bei allen sechs Vergleichen war die
Streuung größer als die gemessene Veränderung. Kleine Einbußen oder
Gewinne lassen sich aus diesen Messungen nicht zuverlässig ableiten.

### Frühere Vergleichsmessung mit Teststrom A (nur I-Bilder)

[Decodertest](examples/video.rs) für A mit vorab getrennten identischen
Bildeinheiten, je einem Thread und fünf Läufen ohne Dateizugriff oder
Pixelvergleich im Messfenster. `avdec_mpeg2video` läuft in GstHarness,
die Rust-Decoder über ihre direkten APIs. Das ist ein Vergleich der
jeweiligen Ausgabepfade, kein isolierter Test der IDCT.

| Decoder | Bilder/s | Größte absolute Abweichung zur I420-Referenz | PSNR |
| --- | ---: | ---: | ---: |
| GStreamer mit libav, avdec_mpeg2video | 2.137 | 0 | Referenz |
| [filmcraft-mpeg2v 0.9.0](https://crates.io/crates/filmcraft-mpeg2v/0.9.0) | 882 | 1 | 67,66 dB |
| [oxideav-mpeg12video 0.0.15](https://crates.io/crates/oxideav-mpeg12video/0.0.15) | 485 | 1 | 68,66 dB |

Alle drei lieferten 1.500 Bilder. Die Pixelvergleiche umfassen alle
228.096.000 I420-Werte in Anzeigereihenfolge. Die Rust-Decoder eignen
sich als weitere Referenzen für M4 und M5. Für andere Auflösungen,
Profile, Halbbilder und Mehrkernbetrieb sind eigene Messungen nötig.

## SD-Wiedergabe unter Last

M5n prüft den vollständigen Wiedergabepfad aus M5m (`1f57fa8`).
Messungen auf Linux x86-64 mit dem Core i9-13900H und GStreamer 1.28.2.
Die Tests erstellen ihre Eingaben selbst. Es werden keine ISO-Daten
benötigt.

### Durchsatz vom Transportstrom bis zum Rohbild

Der [Vergleich](playback.py) erzeugt je Motiv 750 Bilder bei
720 × 576, 25 Hz und 5 Mbit/s Zielrate, davon 499 B-Bilder. Für das
Muxen werden die PTS aus `temporal_reference` innerhalb der Bildgruppen
und die DTS aus der Codierreihenfolge bestimmt. Der bewegte Ball ergab
2.976.040 TS-Bytes, das SMPTE-Testbild 19.409.496. Vor der Zeitmessung
lieferten alle drei Varianten dieselbe lückenlose PTS-Folge mit 40 ms
Bildabstand. In jedem Messlauf müssen 750 Bilder die Senke erreichen.

| Wiedergabekette | Ball, Bilder/s | SMPTE, Bilder/s | Spitzen-RSS Ball / SMPTE |
| --- | ---: | ---: | ---: |
| Eigener Demuxer, Parser und Decoder | 5.043 (83) | 2.113 (8) | 40.866 / 41.102 KiB |
| Eigener Demuxer und Parser mit libav | 5.853 (61) | 2.693 (15) | 78.092 / 78.294 KiB |
| `tsdemux`, `mpegvideoparse` und libav | 5.796 (62) | 2.695 (23) | 78.550 / 78.846 KiB |

Die Tabelle zeigt Mediane aus zwölf Läufen je Variante und Motiv.
In Klammern steht die mediane absolute Abweichung in Bildern/s.
Jede der sechs Reihenfolgen kam zweimal vor. Pro Lauf startete ein
eigener Prozess auf CPU 6. Die Zeitmessung reicht von `PLAYING` bis
`EOS` und enthält den Dateizugriff. `filesrc` liefert 16-KiB-Blöcke
im Push-Modus. `avdec_mpeg2video` verwendet `max-threads=1`. Die
I420-Ausgabe geht ohne Zeitsynchronisation, Prüfsummen oder Python-
Rückrufe an `fakesink`. Der Spitzen-RSS aus `VmHWM` umfasst auch
Python, GStreamer und die jeweils geladenen Bibliotheken.

Der Durchsatz der eigenen Kette lag paarweise beim Ball um 12,6 %
und beim Testbild um 21,5 % unter der Referenz. Mit libav hinter
unserem Parser liegen die Werte nahe der Referenz. Eine Optimierung
sollte deshalb zuerst die Bildrekonstruktion und die Kopie in den
GStreamer-Ausgabepuffer getrennt messen. Der vorliegende Vergleich
trennt diese beiden Kosten noch nicht. Bei diesen Motiven erreicht die
eigene Kette etwa 85- bis 202-fache Echtzeit. Die Messung umfasst
weder eine Bildschirmausgabe noch Audiodecodierung.

### CPU-Profil und Optimierungen nach M5o

Wo verbringt die Rust-Kette ihre CPU-Zeit? Für `c85d21c` haben wir
die obigen Transportströme auf CPU 6 mit **gperftools 2.18.1** bei
997 Hz abgetastet. Nach einem Warmlauf liefen 40 Durchgänge mit Ball
und 23 mit SMPTE. Die Stichproben sind jeweils dem innersten erkennbaren
Aufruf im Plugin oder Kern zugeordnet, einschließlich der von dort
aufgerufenen Kopierfunktionen. Inlining kann die Zuordnung verschieben.

| Anteil an den CPU-Stichproben | Ball (6.163) | SMPTE (8.357) |
| --- | ---: | ---: |
| Bewegungsvektoren und Bewegungskompensation | 33,6 % | 15,2 % |
| Bitzugriff, variable Codes und Koeffizienten | 18,1 % | 46,2 % |
| Inverse Quantisierung und IDCT | 18,2 % | 18,5 % |
| I420-Ausgabe einschließlich Kopien | 12,9 % | 6,2 % |
| Übrige Bilddecodierung | 10,9 % | 5,3 % |
| Bildgrenzen und Videoparser | 2,0 % | 4,1 % |
| TS-Demuxer | 1,1 % | 1,2 % |
| GStreamer und sonstige Laufzeit | 3,2 % | 3,4 % |

Für mehrere übersprungene MPEG-2-Makroblöcke in Folge kopiert der
Decoder den betroffenen Bereich nun zeilenweise aus dem Referenzbild.
Das gilt nur für Frame-Prädiktion mit einem einzigen aktiven Nullvektor.
Bei unvollständigen Referenzen, Feldprädiktion oder
Mittelung bleibt es bei der einzelnen Vorhersage. Für die VLC-Tabellen
liest der Decoder direkt die Breite des Index. Fehlende Bits am Slice-Ende
zählen nur beim Nachschlagen als null. Zum Verbrauch müssen alle Bits
des tatsächlichen Codes vorhanden sein.

Auch nach den Änderungen entfällt beim Ball der größte Anteil auf
Bewegungskompensation (29,1 % von 13.134 Stichproben). Bei SMPTE bleiben
Bitlesen und Koeffizienten mit 44,1 % von 13.816 Stichproben vorn.
Allein `vlc::ac` und `vlc::long_code` machen dort rund 24 % aus.
Die Profile entstanden bei wechselnder Systemlast. Für den Zeitgewinn
verwenden wir die separaten Messpaare.

#### Vergleich mit M5o ohne Profiler

Beide Builds liefen auf demselben Core i9-13900H unter Linux mit Rust
1.100.1, GStreamer 1.28.2 und Release-Optimierungen mit Zeileninformationen.
Pro Motiv liefen zwölf Paare auf CPU 6, abwechselnd zuerst der alte und
der neue Build. Die Prüfsummen und PTS aller 1.500 I420-Bilder stimmten
vor der Zeitmessung überein. Alle sechs zusätzlich direkt mit dem
Decoder verglichenen Elementarströme lieferten bytegleiche Rohbilder.

| Motiv | Bilder/s vorher → nachher | Durchsatz paarweise | CPU-µs/Bild vorher → nachher | CPU-Zeit paarweise | Spitzen-RSS in KiB vorher → nachher |
| --- | ---: | ---: | ---: | ---: | ---: |
| Ball | 4.366 → 4.794 | +10,6 % (2,5) | 229,4 → 208,6 | −9,5 % (2,0) | 41.004 → 40.944 |
| SMPTE | 2.058 → 2.268 | +10,1 % (1,6) | 486,0 → 441,1 | −9,2 % (1,4) | 41.148 → 41.148 |

Absolute Werte sind Mediane pro Build. Prozentwerte sind Mediane der
Änderungen innerhalb der Paare, in Klammern deren mediane absolute
Abweichung in Prozentpunkten. Die Prozess-CPU-Zeit erfasst alle Threads
zwischen `PLAYING` und `EOS`. Unter hoher Fremdlast sank die CPU-Zeit
bei einer Wiederholung auf CPU 6 um 10,4 bzw. 11,0 % und auf CPU 14 um
jeweils rund 11 %. Der Durchsatz streute unter Last deutlich stärker
(MAD von 5,7 bis 21,4 Prozentpunkten).

#### Vergleich mit libav

Zwei getrennte Messreihen mit je zwölf Durchläufen verglichen die neue
Kette mit `tsdemux ! mpegvideoparse ! avdec_mpeg2video` mit einem
Decoder-Thread. Die erste ergab paarweise −8,1 % beim Ball und −11,4 %
bei SMPTE. Beim Ball streute die Referenz stark (MAD 614 Bilder/s bei
einem Median von 5.103). Bei ruhigerem System ergab die Wiederholung
folgende Werte auf CPU 6.

| Motiv | Rust, Bilder/s | Eigener Demuxer und Parser mit libav | GStreamer mit libav | Rust relativ zur Referenz, paarweise |
| --- | ---: | ---: | ---: | ---: |
| Ball | 5.412 | 5.757 | 5.604 | −3,9 % (2,1) |
| SMPTE | 2.342 | 2.660 | 2.637 | −11,3 % (0,3) |

Der eigene Demuxer und Parser erreichen mit libav bei beiden Motiven
mindestens den Durchsatz der Referenz. Die beiden synthetischen Motive
erlauben keine allgemeine Aussage über Spielfilme oder Live-TV.

#### AC-Koeffizienten und VLC-Tabellen

Ausgangspunkt ist `ed88749` mit der optimierten Bitvorschau und
Bewegungskompensation. Die Tabellen B.14 und B.15 liefern nun die
Codelänge, die Anzahl vorangehender Nullen und den Koeffizienten mit
Vorzeichen in einem Zugriff.
Die ersten elf Bits reichen für kurze Codes mit Vorzeichen. Bei langen
Codes sind die ersten sieben Bits null. Die übrigen zehn Bits eines
17-Bit-Fensters indizieren den zweiten Tabellenteil. Der Decoder erkennt
das häufige B.14-Blockende direkt und verwendet beim ersten Koeffizienten
eines Nicht-Intra-Blocks dasselbe Fenster für den Sonderfall `1s`.

Die beiden zur Übersetzungszeit erzeugten Tabellen belegen zusammen
18 statt 6 KiB schreibgeschützte Daten im Linux-Build. Es gibt keine
zusätzlichen Heap-Allokationen. Eine dichtere Anordnung mit drei
Indexbereichen war bei den kleineren I/P/B-Strömen langsamer. Eine
Variante mit gepackten 16-Bit-Einträgen zeigte keinen durchgängigen
Geschwindigkeitsvorteil. Deshalb bleiben die drei Werte getrennt.

Die Messung verwendet den oben beschriebenen Vergleich mit zwölf Paaren
auf CPU 2. Die Tabelle zeigt Mediane und die paarweisen Änderungen mit
MAD in Prozentpunkten. Absolute Raten verschiedener Messreihen hängen
von Auslastung und Takt ab.

| Motiv | Bilder/s vorher → nachher | Durchsatz paarweise | CPU-µs/Bild vorher → nachher | CPU-Zeit paarweise | Spitzen-RSS in KiB vorher → nachher |
| --- | ---: | ---: | ---: | ---: | ---: |
| Ball | 5.474 → 5.492 | +0,33 % (0,54) | 182,60 → 182,09 | −0,28 % (0,46) | 41.168 → 41.196 |
| SMPTE | 2.337 → 2.491 | +6,69 % (0,30) | 427,84 → 401,41 | −6,28 % (0,26) | 41.118 → 41.078 |

Beim Ball bleibt die Änderung innerhalb der Streuung. Bei SMPTE ist
der Gewinn deutlich. Der Spitzen-RSS bleibt bei beiden Motiven innerhalb
der Streuung. In einer getrennten Messreihe auf CPU 2 erreichte die
neue Kette beim Ball 5.531 Bilder/s gegenüber 5.714 mit GStreamer und
libav (paarweise −3,06 %, MAD 0,33). Bei SMPTE waren es 2.459
gegenüber 2.629 Bildern/s (−6,25 %, MAD 1,34).

In den separaten SMPTE-Profilen blieb das Lesen der Bits und
Koeffizienten die größte Gruppe. Ihr Anteil sank von 46,9 % bei
7.513 Stichproben auf 33,5 % bei 10.807 Stichproben. Die Last änderte
sich während der Aufnahme. Aus den Anteilen allein lässt sich daher
kein Zeitgewinn ableiten.

Der Test `all_ac_prefixes_and_truncations_match_the_code_lists` prüft
für beide Tabellen alle 524.286 Bitfolgen der Längen 0 bis 17 gegen
die Codelisten, einschließlich Fehlerart und verbrauchter Bits. Er prüft
auch die Sonderregel für den ersten Nicht-Intra-Koeffizienten. Sechs
erzeugte MPEG-1/2-Elementarströme lieferten bytegleiche Rohbilder.
Für beide TS-Motive stimmten alle 1.500 PTS und Bildprüfsummen mit
`ed88749` überein.

#### Bitvorschau im Videodecoder

Der Vergleich mit `cf7f183` betrifft den Bitleser für Slice-Daten.
Er prüft die vier Bytes der 32-Bit-Vorschau zusammen. Für die letzten
null bis drei Bytes gibt es einen separaten Pfad mit Nullauffüllung.
`peek` und `skip` vergleichen die angeforderte Endposition direkt mit
der tatsächlichen Bitlänge. Die Obergrenze von 16 MiB pro Bild lässt
auch auf 32-Bit-Zielen Spielraum für die Addition. Die eigenständige
Headeranalyse in `video::syntax` bleibt unverändert.

Ein Versuch mit einem 64-Bit-Fenster pro Slice konnte laut separater
Zählung beim Ball 90,1 % und bei SMPTE 85,1 % der Vorschauen aus dem
Fenster bedienen. Trotzdem kostete er auf CPU 14 beim Zeilensprung-Test
paarweise 4,8 % mehr CPU-Zeit (MAD 2,9 Prozentpunkte). Beim Rauschmuster
auf CPU 2 sparte er 6,6 % (MAD 1,6). Der 32-Bit-Leser benötigt keinen
zusätzlichen Zustand und schnitt über die untersuchten Motive und
Kerne gleichmäßiger ab.

Für den isolierten Test liefen beide Decoder im selben Prozess auf
einem Kern des i9-13900H. Zwei unabhängige `DisplayDecoder` erhielten
die vorab getrennten Bilder viermal pro Eingabe in Codierreihenfolge.
Nach jeweils sechs Bildern wechselte die Reihenfolge der beiden Builds,
auch der Start pro Durchlauf wechselte. Gemessen wurde die CPU-Zeit des
Threads für die Aufrufe von `push` mit `CLOCK_THREAD_CPUTIME_ID`.
Die Tabelle zeigt den Median der paarweisen Änderung und in Klammern
die MAD in Prozentpunkten. Negative Werte bedeuten weniger CPU-Zeit.
Diese lokalen Messungen liefen unter hoher Fremdlast.

| Motiv | Messpaare | CPU 2 (P-Kern) | CPU 14 (E-Kern) |
| --- | ---: | ---: | ---: |
| Ball, SD | 500 | −0,79 % (19,49) | — |
| SMPTE, SD | 500 | −1,65 % (3,41) | −0,87 % (4,15) |
| I/P/B | 200 | −1,20 % (5,79) | −0,24 % (3,95) |
| Zeilensprung | 200 | −1,49 % (2,94) | −1,72 % (4,30) |
| Rauschen | 100 | −0,70 % (3,89) | — |
| Ball, MPEG-1 | 40 | +0,03 % (13,84) | — |

Die Unterschiede liegen innerhalb der Streuung. Bei geringerer Last
hatte ein erster Vergleich des 32-Bit-Lesers mit je sechs vollständigen
Durchläufen auf CPU 2 beim Ball 1,2 %, bei SMPTE 1,8 % und beim Rauschen
2,5 % mehr Bilder/s ergeben. Das betrifft nur den Decoderkern.

Für den vollständigen GStreamer-Pfad ergaben zwölf Messpaare auf CPU 2
unter hoher Fremdlast die folgenden Werte. Die prozentualen Änderungen
beziehen sich auf die Paare, die Speicherwerte sind Mediane pro Build.

| Motiv | Durchsatz | CPU-Zeit pro Bild | Spitzen-RSS in KiB vorher → nachher |
| --- | ---: | ---: | ---: |
| Ball | +0,63 % (10,24) | −3,04 % (6,80) | 41.124 → 41.140 |
| SMPTE | −30,94 % (23,02) | +2,07 % (5,74) | 41.116 → 41.100 |

Zur Kontrolle blieb je Build ein Prozess über zwölf weitere Paare
hinweg aktiv. Die Prozesse durften auf den logischen CPUs 0 bis 11
laufen und bauten die Pipeline für jeden Durchgang neu auf. Bei SMPTE
wechselte die Durchsatzänderung auf +22,26 % (MAD 21,70), die CPU-Zeit
pro Bild auf −1,94 % (MAD 2,76). Das Verhältnis von Prozess-CPU-Zeit
zu verstrichener Zeit lag im Median bei 69,4 % für die Basis und 82,7 %
für den neuen Build. Beim Ball lag die Durchsatzänderung bei −0,44 %
(MAD 18,83). Bei dieser Streuung bleibt der Effekt auf den Durchsatz
der gesamten Pipeline offen.

Bei der Wiederholung auf CPU 2 mit je zwölf Messpaaren lag die
CPU-Auslastung des Gesamtsystems einschließlich der Messung im Mittel
bei 9,0 %, die des zweiten Hardware-Threads desselben Kerns bei 0,16 %.
Das Ein-Minuten-Lastmittel erreichte höchstens 1,44. Die Tabelle zeigt
die Mediane pro Build und die paarweisen Änderungen mit MAD in
Prozentpunkten. Bei beiden Motiven überstieg der Durchsatzgewinn die
Streuung der Messpaare. Der Speicherbedarf blieb nahezu gleich.

| Motiv | Bilder/s vorher → nachher | Durchsatz | µs CPU/Bild vorher → nachher | CPU-Zeit pro Bild | Spitzen-RSS in KiB vorher → nachher |
| --- | ---: | ---: | ---: | ---: | ---: |
| Ball | 5.534 → 5.622 | +1,60 % (0,20) | 180,62 → 177,85 | −1,56 % (0,23) | 41.124 → 41.096 |
| SMPTE | 2.540 → 2.585 | +2,04 % (0,42) | 393,61 → 386,75 | −2,01 % (0,39) | 41.106 → 41.116 |

Der Test `mixed_reads_match_individual_bits_across_window_boundaries`
vergleicht Vorschau, Lesen und Überspringen mit einer bitweisen Referenz.
Ein weiterer Test verschiebt den ersten Makroblock durch zusätzliche
Slice-Informationen an alle acht möglichen Bitpositionen und kontrolliert
die drei Bildebenen sowie die Makroblocklängen. Alle sechs generierten
Elementarströme lieferten gegenüber `cf7f183` bytegleiche Rohbilder.
Bei den 1.500 Bildern der beiden TS-Motive stimmten PTS und SHA-256
jeweils überein.

#### Inverse Quantisierung und IDCT

Im SMPTE-Profil auf CPU 2 sank der Anteil der inversen Quantisierung
und IDCT von 22,5 % bei `fcec5c0` (1.550 von 6.902 Stichproben) auf
18,8 % (1.251 von 6.648). Auf Bitzugriff, VLC und Koeffizienten entfielen
danach 44,0 %. Inlining kann die Zuordnung verschieben.

Eine separate Zählung zeigte, wie oft Intra-Blöcke ohne AC-Koeffizienten
auskommen. Beim Ball waren es 619.123 von 637.014 (97,2 %), bei SMPTE
577.768 von 718.374 (80,4 %). Der Decoder erkennt diese Blöcke an der
letzten Scanposition. Ergibt der DC-Wert eine ganze Zahl pro Pixel,
füllt er die acht Zeilen direkt. Bei gebrochenen Werten bleibt die
Paritätskorrektur vor dem Runden erhalten.

Für MPEG-2 verarbeitet die inverse Intra-Quantisierung alle 64 Positionen
in einer Schleife mit einem Nullwert an der separat berechneten DC-Position.
Bei Inter-Blöcken mit Standardmatrix und geradem Skalenwert genügt die
Multiplikation mit dem halben Skalenwert. Die IDCT vereinfacht Zeilen,
in denen nur die erste Spalte belegt sein kann. Sind im ganzen Block
nur die erste Zeile und eventuell Position 63 belegt, genügt eine
Zeilentransformation. Der Beitrag von Position 63 wird vor der einzigen
Rundung nach beiden Achsen addiert.

Die vollständige GStreamer-Kette erreichte gegenüber `fcec5c0` in
zwölf Messpaaren auf CPU 2 beim Ball +4,90 % (MAD 2,07 Prozentpunkte)
und bei SMPTE +4,26 % (0,35). Wegen der größeren Streuung beim Ball
folgte eine zweite Serie mit 24 Paaren je Motiv. Die CPU-Auslastung
des Gesamtsystems einschließlich der Messung betrug dabei im Mittel
11,7 %. Die Tabelle zeigt diese zweite Serie mit Medianen pro Build
und paarweisen Änderungen samt MAD in Prozentpunkten.

| Motiv | Bilder/s vorher → nachher | Durchsatz | µs CPU/Bild vorher → nachher | CPU-Zeit pro Bild | Spitzen-RSS in KiB vorher → nachher |
| --- | ---: | ---: | ---: | ---: | ---: |
| Ball | 5.598 → 5.884 | +5,21 % (1,40) | 178,55 → 169,93 | −4,97 % (1,26) | 41.100 → 41.158 |
| SMPTE | 2.564 → 2.674 | +4,33 % (0,84) | 389,99 → 373,95 | −4,16 % (0,75) | 41.152 → 41.100 |

Ein separater Test auf CPU 2 übergab vorab getrennte Bilder an
`DisplayDecoder` und maß je acht Paare mit wechselnder Reihenfolge.
Nach dem Warmlauf zählte je SD-Motiv ein kompletter Durchgang, bei
den kürzeren Strömen der Median aus drei Durchgängen. Der geringste
Gewinn trat beim dichten Rauschmuster auf.

| Motiv | Bilder/s vorher → nachher | Durchsatz paarweise (MAD in Prozentpunkten) |
| --- | ---: | ---: |
| Ball, SD | 7.371 → 8.008 | +8,60 % (0,13) |
| SMPTE, SD | 2.973 → 3.140 | +5,84 % (0,32) |
| I/P/B | 7.610 → 8.252 | +8,47 % (0,16) |
| Zeilensprung | 7.666 → 8.058 | +5,05 % (0,28) |
| Rauschen | 1.414 → 1.435 | +1,58 % (0,12) |
| Ball, MPEG-1 | 15.633 → 16.516 | +5,54 % (0,27) |

In einem separaten Vergleich auf CPU 2 mit je zwölf Durchläufen pro
Motiv und Kette lagen die drei Varianten nahe beieinander. Beim Ball
lag die Differenz zur Referenz innerhalb der Streuung. Bei SMPTE lag
die Rust-Kette knapp vor der Referenz und knapp hinter der Kombination
aus eigenem Demuxer und Parser mit libav. Diese Messung prüft die
PTS aller drei Ketten. Der Bildvergleich unten gilt für die Rust-Builds.

| Motiv | Rust, Bilder/s | Eigener Demuxer und Parser mit libav | GStreamer mit libav | Rust relativ zur Referenz, paarweise (MAD) |
| --- | ---: | ---: | ---: | ---: |
| Ball | 5.862 | 5.815 | 5.735 | +1,96 % (1,97) |
| SMPTE | 2.679 | 2.687 | 2.656 | +0,81 % (0,28) |

Die Tests vergleichen die Koeffizienten mit der unabhängigen statischen
Referenz und die unbeschnittenen IDCT-Ergebnisse mit einem vollständigen
zweidimensionalen Q23-Matrixprodukt. Die erweiterte Statistik über acht
Millionen Blöcke blieb innerhalb der Genauigkeitsgrenzen. Gegenüber
`fcec5c0` waren alle 2.310 I420-Bilder aus sechs erzeugten MPEG-1/2-
Elementarströmen bytegleich. Für die beiden TS-Motive stimmten außerdem
alle 1.500 PTS und SHA-256-Prüfsummen überein.

#### Bewegungskompensation und Filmsequenzen

Für den Vergleich mit `14a87ee` kamen zwei lokale Filmausschnitte ohne
Ton zu den Testbildern hinzu. Für jedes Motiv liefen 750 Bilder bei
25 Hz in I420 mit 720 × 576 Pixeln durch denselben MPEG-2-Encoder
mit 5 Mbit/s Zielrate und dieselbe TS-Pipeline. Jeder Filmstrom enthält
63 I-, 188 P- und 499 B-Bilder.

| Film und Quelle | Ausschnitt vor der Umwandlung | TS-Bytes |
| --- | --- | ---: |
| [Big Buck Bunny](https://peach.blender.org/about/), © 2008 Blender Foundation | [DASH](https://dash.akamaized.net/akamai/bbb_30fps/bbb_30fps.mpd), `bbb_30fps_1024x576_2500k`, Segmente 75–82 ab 4:56 | 18.088.796 |
| [Tears of Steel](https://mango.blender.org/about/), © 2012 Blender Foundation | [DASH](https://demo.unified-streaming.com/k8s/features/stable/video/tears-of-steel/tears-of-steel.ism/.mpd), `video_eng=2200000`, Zeitwerte 74.400–91.200 in Schritten von 2.400 ab 2:04 | 11.790.420 |

Beide Filme stehen unter [CC BY 3.0](https://creativecommons.org/licenses/by/3.0/).
Wir haben nur die Videospuren lokal zusammengesetzt, die Bildrate und
Größe angepasst und jeweils die ersten 30 Sekunden des Ausschnitts neu
codiert. Das Skript lädt keine Medien herunter. Die Filmdateien und ihre
Umwandlungen bleiben außerhalb des Repositories und der CI.

Die Profile zeigen, wie stark das Motiv den Aufwand verschiebt. In
`14a87ee` entfielen auf die Bewegungskompensation einschließlich der
Vektoren beim Ball 29,9 % der CPU-Stichproben, bei Big Buck Bunny
12,0 % und bei Tears of Steel 17,6 %. Inverse Quantisierung und IDCT
belegten bei den Filmen 42,8 % und 38,7 %. Die Anteile stammen aus
getrennten Profilen auf CPU 2 mit je einem Warmlauf und anschließend
40 Durchläufen beim Ball bzw. 17 je Film. Nach der Optimierung der
Bewegungskompensation entfielen auf sie bei den Filmen 10,0 % bzw.
13,6 %, auf inverse Quantisierung und IDCT 43,1 % bzw. 41,1 %.
Die Anteile dienen der Orientierung. Der Durchsatzvergleich folgt
separat ohne Profiler.

Ein separater Lauf von `14a87ee` zählte die Blöcke unmittelbar vor der
inversen Quantisierung, nach dem direkten Füllen ganzzahliger DC-Blöcke.
Die Filme erfordern pro Bild etwa fünf- bis siebenmal so viele IDCTs wie
SMPTE. Die letzte Spalte zählt die Inter-Blöcke mit höchstens vier
Koeffizienten ungleich null vor der Rückquantisierung.

| Motiv | Intra-Blöcke mit IDCT | Inter-Blöcke mit IDCT | IDCTs pro Bild | Inter mit höchstens vier Werten |
| --- | ---: | ---: | ---: | ---: |
| Ball | 17.891 | 103.498 | 162 | 23,3 % |
| SMPTE | 140.606 | 226.282 | 489 | 5,5 % |
| Big Buck Bunny | 712.626 | 1.809.893 | 3.363 | 63,8 % |
| Tears of Steel | 486.995 | 1.336.846 | 2.432 | 64,0 % |

Der Filter wählt die Interpolation einmal pro Block. Für diagonale
Halbpixelpositionen verwendet er die ungerundeten horizontalen Summen
der vorigen Zeile erneut. Bei zwei Nullvektoren in einem bidirektional
vorhergesagten Frame-Makroblock mittelt er beide Referenzen direkt.
Bei Halbpel-Vektoren rundet er weiterhin jede Prädiktion einzeln vor
der Mittelung. Die Tests vergleichen alle vier Positionen für 8 und 16
Pixel breite Blöcke mit einer pixelweisen Referenz, einschließlich
Halbbildern, versetzten Puffern und abweichenden Zeilenabständen.

Bei wechselnder Auslastung ergab der erste Vergleich mit `14a87ee`
für Big Buck Bunny +2,07 % und für Tears of Steel +2,13 % Durchsatz.
Beim Ball lag die MAD bei 10,27 Prozentpunkten. Die Wiederholung mit
je zwölf Messpaaren auf CPU 2 lief bei durchschnittlich 12,4 %
CPU-Auslastung während der Filmmessung und 18,9 % bei den Testbildern.
Die Tabelle zeigt die Mediane der Builds und die pro Messpaar
berechneten Änderungen mit MAD in Prozentpunkten. Die Unterschiede
bei den Testbildern lagen in dieser Serie innerhalb der Streuung.

| Motiv | Bilder/s vorher → nachher | Durchsatz | µs CPU/Bild vorher → nachher | CPU-Zeit pro Bild | Spitzen-RSS in KiB vorher → nachher |
| --- | ---: | ---: | ---: | ---: | ---: |
| Ball | 5.950 → 6.045 | +1,42 % (1,69) | 167,81 → 165,39 | −1,40 % (1,64) | 41.190 → 41.182 |
| SMPTE | 2.498 → 2.486 | +0,04 % (1,42) | 400,22 → 402,00 | −0,03 % (1,41) | 41.380 → 41.284 |
| Big Buck Bunny | 1.000 → 1.020 | +2,06 % (0,21) | 999,62 → 979,98 | −2,04 % (0,22) | 41.624 → 41.592 |
| Tears of Steel | 1.281 → 1.308 | +2,33 % (0,30) | 780,20 → 764,14 | −2,26 % (0,26) | 41.324 → 41.278 |

Eine weitere Serie mit `--rounds 24` nur für die Testbilder bei
durchschnittlich 9,8 % CPU-Auslastung ergab beim Ball +2,11 % Durchsatz
(MAD 1,22 Prozentpunkte) und bei SMPTE +1,20 % (0,28).

Ein separater Vergleich mit je zwölf Durchläufen pro Kette und Film
auf CPU 2 zeigte einen größeren Abstand zu libav als bei den beiden
Testbildern. Alle drei Varianten lieferten dieselben PTS. Die Spalte
„Hybrid“ verwendet unseren Demuxer und Parser mit `avdec_mpeg2video`,
die Referenz verwendet davor `tsdemux` und `mpegvideoparse`. Der
libav-Decoder lief jeweils mit einem Thread.

| Film | Rust, Bilder/s | Hybrid, Bilder/s | Referenz, Bilder/s | Rust relativ zur Referenz (MAD in Prozentpunkten) | Spitzen-RSS Rust / Referenz in KiB |
| --- | ---: | ---: | ---: | ---: | ---: |
| Big Buck Bunny | 1.021 | 1.889 | 1.872 | −45,43 % (0,39) | 41.606 / 79.814 |
| Tears of Steel | 1.304 | 2.345 | 2.325 | −43,98 % (0,22) | 41.286 / 79.508 |

Die Hybridkette erreicht bei beiden Filmen den Durchsatz der Referenz.
Der größte Abstand entsteht demnach bei der Videodecodierung einschließlich
der Übergabe der Rohbilder. Der Spitzen-RSS umfasst den gesamten Prozess
einschließlich der geladenen Bibliotheken. Zwei Ausschnitte in SD erlauben
keine allgemeine Aussage über anderes Material oder andere CPUs.

Die Rohbilder der acht MPEG-1/2-Elementarströme waren gegenüber
`14a87ee` bytegleich (3.810 Bilder). Auch alle 3.000 Zeitstempel und
Bildprüfsummen aus den vier TS-Strömen stimmten zwischen den beiden
Rust-Builds überein. Ein separater Vergleich mit libav auf denselben
Film-Elementarströmen ergab folgende absolute Abweichungen für die
8-Bit-Samples in Anzeigereihenfolge.

| Film | Maximum Y / Cb / Cr | Mittlerer absoluter Fehler Y / Cb / Cr |
| --- | ---: | ---: |
| Big Buck Bunny | 3 / 3 / 2 | 0,017030 / 0,015631 / 0,014627 |
| Tears of Steel | 3 / 2 / 2 | 0,011692 / 0,011447 / 0,011082 |

#### Sparse-IDCT und inverse Quantisierung

Ausgangspunkt ist `004a229`. Der Decoder markiert beim Lesen der
Koeffizienten die belegten Positionen in einer 64-Bit-Maske. Die Bits
entsprechen der Position im 8×8-Block nach Anwendung der Scanreihenfolge.
Bei MPEG-2 mit bis zu 16 codierten Positionen kombiniert der Decoder
inverse Quantisierung und IDCT. Er berechnet für jede belegte Position
nur den Beitrag zum oberen linken 4×4-Quadranten. Die anderen drei
ergeben sich durch Spiegeln mit Vorzeichenwechsel bei ungeraden
Frequenzen. Die vorberechneten Gewichte belegen 8 KiB. Sie entstehen
beim Übersetzen aus denselben Q23-Konstanten wie die separierbare IDCT.
Nach Sättigung und Paritätskorrektur wird nur einmal gerundet.
Bei mehr als 16 Positionen und für MPEG-1 bleibt die separierbare IDCT.

Im Vorversuch mit den Grenzen 12, 16 und 24 lieferte 16 bei beiden
Filmausschnitten den höchsten Durchsatz im Decoderkern. Die Grenze ist
eine Optimierung für diese Messumgebung. Eine getrennte Zählung nach dem
direkten Füllen ganzzahliger Intra-DC-Blöcke ergab die folgenden Anteile.
Der Intra-DC-Wert zählt auch dann als belegt, wenn er null ist.
Eine nachträgliche Paritätskorrektur erhöht die Zahl der markierten
Positionen nicht.

| Motiv | Blöcke mit IDCT | Davon mit bis zu 16 Positionen | Anteil |
| --- | ---: | ---: | ---: |
| Big Buck Bunny | 2.522.519 | 2.207.206 | 87,5 % |
| Tears of Steel | 1.823.841 | 1.654.603 | 90,7 % |
| Ball | 121.389 | 89.111 | 73,4 % |
| SMPTE | 366.888 | 56.388 | 15,4 % |
| Rauschen | 237.600 | 1 | < 0,001 % |

Die vollständige GStreamer-Kette lief je Motiv in zwölf Messpaaren
mit wechselnder Reihenfolge auf CPU 2. Die mittlere CPU-Auslastung des
Gesamtsystems betrug 10,5 %. Die Tabelle zeigt Mediane pro Build und
die paarweisen Änderungen mit MAD in Prozentpunkten. Bei SMPTE liegt
die Änderung innerhalb der Streuung. Beim Spitzen-RSS blieb der
Unterschied in den Medianen bei allen Motiven unter 100 KiB.

| Motiv | Bilder/s vorher → nachher | Durchsatz | µs CPU/Bild vorher → nachher | CPU-Zeit pro Bild | Spitzen-RSS in KiB vorher → nachher |
| --- | ---: | ---: | ---: | ---: | ---: |
| Big Buck Bunny | 998 → 1.211 | +20,94 % (0,57) | 988,14 → 818,53 | −17,27 % (0,11) | 41.680 → 41.652 |
| Tears of Steel | 1.305 → 1.579 | +20,92 % (0,34) | 766,05 → 633,40 | −17,29 % (0,22) | 41.370 → 41.276 |
| Ball | 6.187 → 6.318 | +2,50 % (0,36) | 161,57 → 158,26 | −2,41 % (0,32) | 41.178 → 41.192 |
| SMPTE | 2.711 → 2.719 | +0,53 % (0,73) | 368,58 → 367,79 | −0,56 % (0,67) | 41.278 → 41.234 |

Ein separater Test mit vorab getrennten Bildern prüfte den ungünstigen
Fall fast durchgehend dichter Blöcke. Beim Rauschmuster sank der
Durchsatz von `DisplayDecoder` in acht Messpaaren von 1.427 auf 1.423
Bilder/s (−0,30 %, MAD 0,10 Prozentpunkte). Der Decoder muss die Maske
auch dann aufbauen und auswerten, wenn er anschließend die separierbare
IDCT verwendet. In dieser Sequenz profitierte nur ein Block vom neuen
Pfad. Während der späteren Motive stieg die Systemauslastung auf über
90 %. Daher folgte eine Wiederholung aller acht Motive mit je sechs
Messpaaren bei durchschnittlich 20,4 % Systemauslastung.

| Motiv | Bilder/s im Decoderkern vorher → nachher | Durchsatz paarweise (MAD in Prozentpunkten) |
| --- | ---: | ---: |
| Big Buck Bunny | 1.080 → 1.315 | +21,96 % (0,91) |
| Tears of Steel | 1.392 → 1.712 | +23,15 % (1,63) |
| Ball | 8.030 → 8.189 | +2,06 % (1,99) |
| SMPTE | 3.077 → 3.091 | −0,56 % (2,64) |
| I/P/B | 8.301 → 8.407 | +1,31 % (0,06) |
| Zeilensprung | 8.041 → 8.206 | +2,01 % (0,52) |
| Rauschen | 1.408 → 1.396 | −0,10 % (1,05) |
| Ball, MPEG-1 | 16.518 → 16.653 | +0,99 % (0,93) |

Separate CPU-Profile mit je 17 Durchläufen der vollständigen Rust-Kette
zeigen weiterhin zwei Schwerpunkte. Bei Big Buck Bunny entfallen 32,7 %
der Stichproben auf inverse Quantisierung und IDCT, 27,6 % auf Bitzugriff
und VLC. Bei Tears of Steel sind es 28,9 % und 25,8 %. Die Anteile sind
wegen Inlining und wechselnder Systemlast nur Richtwerte.

In der getrennten Messung mit je zwölf Durchläufen der drei
Wiedergabeketten auf CPU 2 sank der Durchsatzabstand zur Referenz mit
einem libav-Decoder-Thread bei beiden Filmen um rund elf Prozentpunkte.
Die Hybridkette verwendet wie oben unseren Demuxer und Parser mit libav.
Alle drei Ketten lieferten dieselben Zeitstempel.

| Film | Rust, Bilder/s | Hybrid, Bilder/s | Referenz, Bilder/s | Rust relativ zur Referenz (MAD in Prozentpunkten) | Spitzen-RSS Rust / Referenz in KiB |
| --- | ---: | ---: | ---: | ---: | ---: |
| Big Buck Bunny | 1.230 | 1.896 | 1.869 | −34,14 % (0,48) | 41.562 / 79.820 |
| Tears of Steel | 1.581 | 2.361 | 2.343 | −32,40 % (0,36) | 41.244 / 79.480 |

Die Rohbilder der acht MPEG-1/2-Elementarströme waren gegenüber
`004a229` bytegleich (3.810 Bilder). In den vier TS-Strömen stimmten
alle 3.000 PTS und SHA-256-Bildprüfsummen überein. Die Abweichungen
zu libav auf den Film-Elementarströmen blieben unverändert. Die Tests
prüfen beide Scanreihenfolgen, eigene Quantisierungsmatrizen, den
Übergang zum dichten Pfad und alle 4.096 möglichen rekonstruierten
Inter-DC-Werte. Vor der Begrenzung auf den Ausgabebereich vergleichen
sie die Sparse-IDCT mit einem vollständigen zweidimensionalen
Q23-Matrixprodukt.

Die [statische Prüfung](CONFORMANCE.md) mit kontrollierten Referenzbildern
lief für beide Filme über je 750 Bilder. Alle exakt zu rekonstruierenden
Samples stimmten überein. Bei Big Buck Bunny wichen 504 von 161.441.216
Samples mit IDCT von der Gleitkommareferenz ab, bei Tears of Steel
257 von 116.725.824. Die maximale Differenz betrug jeweils eine Stufe.
Die dynamische Prüfung bestätigte für beide Filme die Bilddaten und das
nominale Zeitraster des Plugins gegenüber dem Decoderkern.

#### Kosten der Sparse-IDCT und Blockrekonstruktion

Für `6f14e3b` haben wir die CPU-Stichproben der vollständigen
Rust-Wiedergabekette feiner aufgeteilt. Die Messung lief auf CPU 2 des
i9-13900H mit Rust 1.100.1, LLVM 23.1.5 und dem normalen x86-64-Release-Build
mit Zeileninformationen. Nach einem Warmlauf folgten bei 997 Hz je 24
Durchläufe der Filme, 40 beim Ball und 23 bei SMPTE. Jede Stichprobe
zählt einmal am innersten auflösbaren Aufruf im Projekt. Bei Kopien in
der C-Laufzeit zählt der Aufrufer. Inlining und die Zuordnung einzelner
Maschinenbefehle zu Quellzeilen begrenzen die Genauigkeit.

| Anteil an allen CPU-Stichproben | Big Buck Bunny | Tears of Steel | Ball | SMPTE |
| --- | ---: | ---: | ---: | ---: |
| Stichproben insgesamt | 15.140 | 12.864 | 5.048 | 6.833 |
| Sparse-IDCT einschließlich inverser Quantisierung | 24,2 % | 22,8 % | 6,1 % | 1,3 % |
| Dichte Transformation und Pfadauswahl | 9,2 % | 6,9 % | 4,3 % | 16,6 % |
| Restwerte zur Vorhersage addieren, begrenzen und schreiben | 9,7 % | 9,8 % | 2,9 % | 2,9 % |
| Intra-Blöcke füllen und schreiben | 0,9 % | 0,9 % | 1,5 % | 0,7 % |
| Übrige Blockverwaltung | 3,1 % | 3,3 % | 3,6 % | 1,9 % |
| Ausgabe in den I420-Puffer des Plugins | 3,4 % | 4,1 % | 16,4 % | 7,0 % |
| Bitzugriff, VLC und Koeffizienten | 29,9 % | 27,2 % | 19,5 % | 44,4 % |
| Bewegungskompensation und Vektoren | 11,6 % | 16,5 % | 28,7 % | 12,2 % |
| Übrige Verarbeitung | 8,1 % | 8,5 % | 17,0 % | 13,1 % |

Die folgende Aufteilung ist in der Zeile zur Sparse-IDCT bereits enthalten.
Der Nenner bleibt die gesamte Wiedergabekette. Die Zeilen beziehen sich
auf [sparse.rs](../src/video/decoder/transform/sparse.rs) in `6f14e3b`.

| Arbeitsschritt | Big Buck Bunny | Tears of Steel |
| --- | ---: | ---: |
| 16 Basisprodukte pro Position akkumulieren (75–76) | 8,1 % | 7,4 % |
| Quadranten kombinieren, runden und ablegen (90–105) | 5,1 % | 5,1 % |
| Ausgabewerte begrenzen (`transform.rs`, 66–67 und 80) | 3,3 % | 3,4 % |
| Inverse Quantisierung (33–34) | 3,3 % | 2,7 % |
| Maske durchlaufen und Gruppe wählen (67–74) | 2,0 % | 1,9 % |
| Paritätskorrektur (79–86) | 0,7 % | 0,6 % |
| Initialisierung, DC-Sonderfall und übrige Arbeit | 1,7 % | 1,7 % |

**Warum die Addition auffällt.** Im Release-Plugin liegen bei beiden
Filmen allein rund 9 % der Stichproben auf `decoder.rs:1138`. Die
Disassemblierung zeigt 64 einzeln ausgeführte Additionen mit bedingten
Kopien für die Sättigung. Variante A verschiebt die unveränderte Schleife
in eine eigene Funktion `add_block` mit `#[inline(never)]`. LLVM erzeugt
auf diesem Rechner je Zeile ein `paddw` und ein `packuswb` für acht
Pixel. Die Schleife benötigt weder Intrinsics noch `unsafe`. Die Wahl
der Maschinenbefehle hängt von Compiler und Zielplattform ab.

Variante B kombiniert A mit einem Versuch zur Begrenzung der Inter-Restwerte.
Die Sparse-IDCT gibt dabei gerundete `i16` zurück. Erst die Summe mit der
Vorhersage wird auf 0 bis 255 begrenzt. Für jede Vorhersage in diesem
Bereich liefert das dasselbe Pixel wie eine zusätzliche vorangehende
Begrenzung des Restwerts auf −256 bis 255. Bei höchstens 16 Positionen
plus Paritätskorrektur, Koeffizientenbeträgen bis 2.048 und Achsgewichten
unter 1/2 liegt der Betrag nach Rundung bei höchstens 8.704. Damit passt
auch die Summe in `i16`. Ein separater Test verglich alle 4.456.704
Kombinationen dieses Bereichs mit den 256 Vorhersagewerten. B ändert den
internen Wertebereich von `inter_block`.

Der Decoder verwendet Variante C. Sie übernimmt die separate Addition
aus A. Wie in B passen die gerundeten Werte vor
der Begrenzung in `i16`. C prüft die Schranke beim Übersetzen und begrenzt
im Anschluss alle 64 Werte blockweise auf −256 bis 255. Damit bleiben auch
die Zwischenergebnisse von `inter_block` gleich. Im untersuchten Build
verwendet LLVM dafür acht Paare `pmaxsw` und `pminsw`.

Die Versuche liefen in einer separaten Kopie. Die Tabelle vergleicht
jeweils zwölf Messpaare der kompletten GStreamer-Kette mit `6f14e3b`
auf CPU 2. Die Änderungen beziehen sich jeweils auf die Basis. Sie sind
nicht additiv. Die Zahlen sind die Mediane der jeweiligen Messserie.

| Variante und Motiv | Bilder/s vorher → nachher | Durchsatz paarweise (MAD in Prozentpunkten) | µs CPU/Bild vorher → nachher | Spitzen-RSS in KiB vorher → nachher |
| --- | ---: | ---: | ---: | ---: |
| A · Big Buck Bunny | 1.231 → 1.353 | +9,82 % (0,26) | 812,26 → 739,16 | 41.648 → 41.612 |
| A · Tears of Steel | 1.552 → 1.705 | +9,69 % (1,05) | 644,35 → 586,36 | 41.332 → 41.284 |
| B · Big Buck Bunny | 1.211 → 1.373 | +13,37 % (0,43) | 825,58 → 727,97 | 41.588 → 41.704 |
| B · Tears of Steel | 1.571 → 1.771 | +12,87 % (0,60) | 636,30 → 564,68 | 41.238 → 41.314 |
| B · Ball | 6.107 → 6.387 | +4,49 % (0,45) | 163,74 → 156,56 | 41.142 → 41.098 |
| B · SMPTE | 2.658 → 2.743 | +3,06 % (0,36) | 376,12 → 364,49 | 41.236 → 41.296 |
| C · Big Buck Bunny | 1.234 → 1.388 | +12,62 % (0,47) | 810,31 → 720,51 | 41.608 → 41.594 |
| C · Tears of Steel | 1.570 → 1.769 | +12,42 % (0,23) | 636,79 → 565,01 | 41.290 → 41.394 |
| C · Ball | 5.717 → 5.935 | +4,35 % (0,85) | 174,82 → 168,47 | 41.148 → 41.104 |
| C · SMPTE | 2.549 → 2.655 | +2,64 % (0,94) | 392,32 → 376,58 | 41.346 → 41.304 |

Alle drei Prototypen lieferten für acht MPEG-1/2-Elementarströme dieselben
3.810 I420-Bilder wie `6f14e3b`. In der GStreamer-Kette stimmten PTS und
SHA-256 für alle 750 Bilder je gemessenem Motiv überein. Die mittlere
Auslastung des Gesamtsystems betrug bei A und B zusammen 13,2 %, bei C
13,3 %. Die Unterschiede zwischen B und C sind klein. C bewahrt den
bisherigen Wertebereich und lässt sich mit den unveränderten Tests für
die vorzeichenbehafteten Restwerte prüfen.

Ein separater Vergleich von C mit der GStreamer-Referenz und einem
libav-Decoder-Thread ergab bei Big Buck Bunny 1.389 gegenüber 1.885
Bildern/s (−26,18 %, MAD 0,41 Prozentpunkte). Bei Tears of Steel
waren es 1.782 gegenüber 2.342 Bildern/s (−23,90 %, MAD 0,33).
Die Hybridkette mit unserem Demuxer und Parser vor libav erreichte
1.894 bzw. 2.373 Bilder/s. Die drei Ketten lieferten dieselben PTS.
Die Werte stammen aus je zwölf Durchläufen pro Kette und Film bei
durchschnittlich 8,4 % Systemauslastung.

Mit C entfielen in separaten Profilen über je 17 Durchläufe noch 1,4 %
bzw. 1,3 % der Stichproben auf die Inter-Addition. Die größten verbleibenden
Anteile hatten Bitzugriff und VLC (32,3 % bzw. 31,5 %) sowie die Sparse-IDCT
einschließlich inverser Quantisierung (25,7 % bzw. 24,0 %). Die Prozentwerte
beziehen sich auf die jeweils neue Gesamtlaufzeit. In Kurzversuchen mit
den ersten 24 Bildern beider Filme brachten eine eigene Behandlung
einzelner AC-Koeffizienten, vorgezogene Rundungsadditionen und ein
separater Zweig für das Vorzeichen der Paritätskorrektur keinen
konsistenten zusätzlichen Vorteil.

#### Bitleser und VLC nach der Blockrekonstruktion

In `bc62fa3` entfällt bei den Filmen fast ein Drittel der CPU-Stichproben
auf Bitzugriffe, variable Codes und das Eintragen der Koeffizienten.
Die Vorschau allein erklärt jeweils rund 4,4 %. Bei jedem AC-Code werden
auch Tabellenindex, Verbrauch und Zielposition neu bestimmt. Die nächste
Vorschau hängt von der gerade ermittelten Codelänge ab.

Für die Profile der vollständigen Rust-Kette lief gperftools auf CPU 2
mit 997 Hz. Auf einen Warmlauf folgten 24 Durchläufe je Film, 40 für Ball
und 23 für SMPTE.
Die mittlere Systemauslastung betrug 9,2 %. Jede Stichprobe zählt einmal,
nach der innersten zuordenbaren Projektfunktion einschließlich Inlining.
Die Zuordnung einzelner Maschinenbefehle zu Quellzeilen ist näherungsweise.

| Anteil an allen CPU-Stichproben | Big Buck Bunny | Tears of Steel | Ball | SMPTE |
| --- | ---: | ---: | ---: | ---: |
| Stichproben insgesamt | 13.463 | 10.383 | 4.782 | 6.351 |
| AC-Tabelle und Auswertung (`decode_ac`) | 8,80 % | 7,25 % | 4,52 % | 16,08 % |
| Scan, Blockeintrag und Maske | 7,31 % | 6,01 % | 2,53 % | 14,09 % |
| Bitvorschau einschließlich Slice-Ende | 4,39 % | 4,36 % | 4,14 % | 6,52 % |
| Prüfen und Weiterschalten (`skip`) | 4,18 % | 3,43 % | 1,67 % | 4,22 % |
| Weitere VLC-Funktionen, etwa für Bewegung und DC | 4,80 % | 7,18 % | 5,75 % | 2,72 % |
| **Bitleser, VLC und Koeffizienten einschließlich übriger Aufrufe** | **32,41 %** | **31,06 %** | **20,77 %** | **46,06 %** |

**Lokales 64-Bit-Fenster.** Nach DC bzw. dem ersten
Inter-Koeffizienten liest der Decoder auf
64-Bit-Zielen acht vollständige Bytes. Auch bei sieben Bits Versatz
reichen die verbleibenden 57 Bits für drei reguläre B.14-Codes mit
Vorzeichen (höchstens 51 Bits). Ein Blockende beendet die Schleife
sofort. Escape und ungültige Präfixe gehen ab ihrer ursprünglichen
Bitposition an den Einzeldecoder. Nach einem Escape kann der Decoder
wieder ein volles Fenster nutzen. Die Scanposition wird für jeden
Koeffizienten geprüft. Bei weniger als acht Bytes, für B.15 und auf
32-Bit-Zielen bleibt die Einzeldecodierung erhalten.

Separate Zähler erfassen die Vorschauen für AC-Symbole einschließlich
Blockende, ohne DC, ersten Inter-Koeffizienten oder Escape-Nutzbits.
Eine erneute Vorschau im Einzeldecoder für einen Escape zählt mit.
Die Zeitmessungen liefen jeweils ohne Zähler.

| Motiv | Symbole in B.14 | Vorschauen im neuen Decoder | Rückgang | Fenster mit drittem Zugriff |
| --- | ---: | ---: | ---: | ---: |
| Big Buck Bunny | 18.859.257 | 7.612.297 | 59,64 % | 71,9 % |
| Tears of Steel | 12.000.436 | 5.084.913 | 57,63 % | 66,0 % |
| Ball | 2.162.087 | 1.514.444 | 29,95 % | 30,8 % |
| SMPTE | 18.067.770 | 6.819.926 | 62,25 % | 85,4 % |

Bei den Filmen gelangen nur 0,57 % bzw. 0,70 % der Symbole wegen eines
kurzen Slice-Rests in die Einzelschleife. Keiner dieser vier Ströme
verwendet B.15. Der Decoder richtet die Tabelleneinträge auf 64-Bit-Zielen
an vier Bytes aus. Beide Tabellen zusammen wachsen von 18 auf 24 KiB
konstanten Speicher. Der Decoder benötigt dafür weder Heap-Speicher
noch `unsafe` oder neue Abhängigkeiten.

Im untersuchten x86-64-Build entrollt LLVM die drei Zugriffe. Ein
`bswap` bereitet das 64-Bit-Wort vor, danach wird es im Register um
die jeweilige Codelänge verschoben. Bei drei Bytes pro Eintrag errechnet
ein zusätzliches `lea` den dreifachen Index. Mit vier Bytes steht der
Faktor direkt in der Speicheradresse. Breite, Nullenlauf und Pegel werden
weiter einzeln gelesen. Die `.text`-Sektion des Plugins wächst in diesem
Build um 800 Bytes. Der nächste Tabellenindex hängt weiterhin von der
vorigen Codelänge ab.

**Varianten im Decoderkern.** Ein früher Versuch mit einem zweiten kurzen
Code aus der 32-Bit-Vorschau brachte in Kurzläufen mit jeweils 24 Bildern
bei den Filmen +2,18 % und +1,89 %. Bei SMPTE und einem I/P/B-Strom
sank der Durchsatz um 7,76 % bzw. 8,32 %. Diese Variante wurde verworfen.

Für den Vergleich der 64-Bit-Varianten wurden die vollständigen Ströme
vorab in Bilder zerlegt. Ein Durchlauf zum Aufwärmen ging der Zeitmessung
mit `DisplayDecoder` voraus. Je Motiv liefen acht Runden auf CPU 2 in
rotierender und umgekehrter Reihenfolge. Die erste Ergebnisspalte
vergleicht die neue Version mit `bc62fa3`. Die beiden rechten Spalten
vergleichen sie direkt mit jeweils einer Abwandlung, bei der entweder
die Einträge drei Bytes belegen oder nur zwei Codes ins Fenster genommen
werden. Alle Angaben sind paarweise Mediane der Durchsatzänderung mit
MAD in Prozentpunkten. Die Spalten lassen sich nicht addieren.

| Motiv | Gegen Basis | Gegen 3 statt 4 Bytes | Gegen 2 statt 3 Codes |
| --- | ---: | ---: | ---: |
| Big Buck Bunny | +6,88 % (1,13) | +0,71 % (1,49) | +1,86 % (1,68) |
| Tears of Steel | +6,30 % (1,39) | −0,57 % (1,61) | +0,19 % (1,86) |
| Ball | +2,74 % (0,62) | +1,24 % (1,22) | +1,31 % (0,35) |
| SMPTE | +18,61 % (0,50) | +4,81 % (0,57) | +3,93 % (0,40) |
| I/P/B | +12,74 % (0,33) | +2,85 % (0,57) | +2,59 % (0,58) |
| Interlaced | +14,75 % (0,57) | +2,78 % (0,44) | +2,50 % (0,18) |
| Rauschen | +23,14 % (0,05) | +5,28 % (0,13) | +5,31 % (0,18) |
| Ball, MPEG-1 | +3,10 % (0,64) | +1,01 % (0,53) | +1,09 % (0,98) |

Bei beiden Filmen lag die neue Version in allen acht Runden vor der Basis.
Der isolierte Vorteil der größeren Tabellen liegt dort innerhalb der
Streuung. Für SMPTE, Rauschen, I/P/B und Interlaced lohnen sich auf
diesem Rechner sowohl die vier Bytes pro Eintrag als auch der dritte
Code. Auf anderen Architekturen liegen nur Build-Prüfungen vor.

**Vollständige GStreamer-Kette.** Vergleich von `bc62fa3` mit dem
64-Bit-Fenster unter Linux x86-64, Core i9-13900H, CPU 2, rustc 1.100.1
und LLVM 23.1.5. Pro Motiv liefen zwölf Messpaare mit wechselnder
Reihenfolge. Beide Builds lieferten für alle 750 Bilder je Motiv gleiche
PTS und SHA-256-Prüfsummen. Die Tabelle zeigt Mediane. Die Änderung ist
der Median der zwölf einzelnen Verhältnisse, jeweils mit MAD in
Prozentpunkten. Sie kann daher vom Verhältnis der beiden Mediane abweichen.

| Motiv | Bilder/s Basis → 64 Bit | Durchsatz paarweise | CPU-µs/Bild Basis → 64 Bit | Spitzen-RSS in KiB Basis → 64 Bit |
| --- | ---: | ---: | ---: | ---: |
| Big Buck Bunny | 1.123 → 1.196 | +3,83 % (1,88) | 890,28 → 836,27 | 41.564 → 41.632 |
| Tears of Steel | 1.523 → 1.610 | +4,92 % (1,03) | 656,17 → 620,67 | 41.306 → 41.300 |
| Ball | 5.901 → 5.971 | +1,14 % (2,15) | 169,35 → 167,36 | 41.106 → 41.148 |
| SMPTE | 2.487 → 2.890 | +14,67 % (1,93) | 401,76 → 345,77 | 41.248 → 41.308 |

Die mittlere Systemauslastung betrug 18,3 %, auf dem zweiten logischen
Prozessor desselben Kerns 4,1 %. Beim Ball und beim Spitzen-RSS aller
Motive bleibt die Änderung innerhalb der Streuung. Eine erste Serie bei
79,5 % Systemlast wurde getrennt ausgewertet. Dort betrug die Streuung
bei Tears of Steel 10,19 Prozentpunkte gegenüber +2,91 % Durchsatz.

Im separaten Vergleich mit `avdec_mpeg2video max-threads=1` erreichte
der Decoder bei Big Buck Bunny 1.363 gegenüber 1.733 Bildern/s (paarweise
−22,38 %, MAD 1,28 Prozentpunkte). Bei Tears of Steel waren es 1.833
gegenüber 2.302 Bildern/s (−20,28 %, MAD 0,75). Mit unserem Demuxer und
Parser vor libav erreichte die Hybridkette 1.771 bzw. 2.320 Bilder/s.
Alle drei Ketten lieferten die gleichen PTS. Die zwölf Durchläufe pro
Kette und Film liefen bei durchschnittlich 14,6 % Systemauslastung.

**Verbleibende Kosten.** In separaten Profilen des neuen Decoders über je
17 Durchläufe sank der Anteil von Bitlesen, VLC und Koeffizienten
auf jeweils 27,2 % (2.477 von 9.118 bzw. 1.954 von 7.191 Stichproben).
Allein das Eintragen der Blockwerte und die Maske machten noch 4,4 %
bzw. 4,3 % aus. Inverse Quantisierung und IDCT zusammen erreichten
40,1 % bzw. 33,2 %. Die Anteile beziehen sich auf die jeweilige
Gesamtlaufzeit.

**Korrektheit.** Acht MPEG-1/2-Elementarströme ergaben dieselben
3.810 I420-Bilder wie `bc62fa3`. Statische und dynamische Prüfungen der
beiden Filme liefen über jeweils 750 Bilder. Ein separater Test verglich
die Blockschleife mit der bisherigen Einzeldecodierung bei 26.214.390
Präfixfällen, 65.536 längeren, deterministisch erzeugten Eingaben und
gezielten Grenzfällen. Beide Wege nutzen dieselben Einzelsymbolfunktionen.
Verglichen wurden Rückgabewert oder Fehler, Bitposition, DC-Prädiktor
und alle 64 Blockwerte einschließlich Teilergebnissen. Ein Regressionstest
prüft zwei 17-Bit-Codes und einen Escape, dessen letztes Bit außerhalb
des Fensters liegt. Er prüft auch einen unvollständig übertragenen
Pegelwert und eine Überschreitung der letzten Scanposition.

#### Quadranten, Rundung und Sample-Ausgabe der Sparse-IDCT

Im Vergleich zu `16a284d` teilen sich Intra- und Inter-Blöcke den
[Abschluss der Sparse-IDCT](../src/video/decoder/transform/sparse.rs)
für MPEG-2. Die Multiplikationen, die schnelle Rückgabe für reine
Inter-DC-Blöcke, der dichte Pfad und MPEG-1 bleiben unverändert.
Auf dem Core i9-13900H sank die CPU-Zeit im Decoderkern bei beiden
Filmen um rund 3 %. In der GStreamer-Kette stieg der Durchsatz bei
Big Buck Bunny um 2,72 % und bei Tears of Steel um 2,03 %.

**Wo die Zeit anfällt.** Die beiden GStreamer-Profile des
64-Bit-VLC-Fensters wurden nach Befehlsadressen ausgewertet. Der
Maschinencode in `.text` war bytegleich zu `16a284d`. Die Prozentwerte
beziehen sich auf alle 9.118 bzw. 7.191 CPU-Stichproben der jeweiligen
Kette. Diese Gruppen ersetzen die bisherige Aufteilung nach Quellzeilen.
Die Anteile sind keine isolierten Laufzeiten einzelner Befehle.

| Arbeit im bisherigen x86-64-Build | Big Buck Bunny | Tears of Steel |
| --- | ---: | ---: |
| Vier Teilsummen laden | 0,99 % | 0,88 % |
| Summen und Differenzen der Spiegelbilder bilden | 2,43 % | 1,95 % |
| Rundungszuschlag addieren und verschieben | 1,61 % | 1,27 % |
| Samples in der Quadrantenschleife schreiben | 0,99 % | 0,90 % |
| Intra-Samples einzeln begrenzen | 0,99 % | 1,14 % |
| Inter-Block begrenzen, einschließlich Lesen und Schreiben | 2,17 % | 1,89 % |
| Initialisierung und Schleifensteuerung | 0,49 % | 0,40 % |
| **Gesamter Abschnitt** | **882 (9,67 %)** | **606 (8,43 %)** |

**Rundung und Spiegelung.** Der Anteil mit zwei geraden Frequenzindizes
geht in alle vier gespiegelten Samples mit positivem Vorzeichen ein.
Daher kann der Decoder den Q46-Zuschlag `1 << 45` einmal zu diesem
Anteil addieren. Die Division durch `2^46` erfolgt für jedes Sample
erst nach allen Additionen und Subtraktionen. Auch negative Halbstufen
runden so zur größeren ganzen Zahl. Der bisherige Compiler fasste je
zwei Zuschläge zusammen. Im untersuchten Maschinencode sinkt die Zahl
der Zuschläge von 32 auf 16 pro Block. Alle 64 Verschiebungen bleiben.

**Ausgabe.** Intra und Inter erzeugen zunächst 64 vorzeichenbehaftete
`i16`-Werte. Maximal 16 belegte Positionen und eine zusätzliche
Paritätskorrektur tragen jeweils höchstens 512 bei. Damit passen auch
die unbeschnittenen Ergebnisse in `i16`. Eine Prüfung zur Übersetzungszeit
sichert diese Grenze. Die gemeinsame Funktion `finish` wird separat
übersetzt. Der x86-64-Build rollt die Schleife vollständig aus und
spart das vorherige Nullen des Ausgabeblocks. Die Verknüpfung der
Q46-Summen bleibt skalar. Für Intra begrenzen und packen jetzt vier
`packuswb`-Befehle die 64 Werte auf 0 bis 255. Bisher gab es pro
Sample einen bedingten Sprung. Inter begrenzt weiterhin je acht Werte
gemeinsam auf −256 bis 255.

Die Codeerzeugung hängt von der Zielplattform ab. Ein separater
`rustc -O`-Build für `aarch64-apple-darwin` verwendet für die
Intra-Sättigung vier Paare `sqxtun` und `sqxtun2`. Auf
`thumbv7em-none-eabi` bleibt ein Aufruf von `__aeabi_memclr` für
den Ausgabeblock erhalten. Laufzeiten liegen nur für Linux auf x86-64 vor.

Eine separat instrumentierte Version zählte 1.926.234 bzw.
1.444.618 Aufrufe der Quadrantenschleife, davon 556.465 bzw. 424.999
für Intra. Damit entfallen pro Film rechnerisch 35,6 bzw. 27,2 Millionen
bedingte Sprünge bei der Intra-Ausgabe. Das sagt nichts darüber aus,
wie oft die CPU einen Sprung falsch vorhergesagt hätte.

**Vorauswahl.** Pro Film und Serie liefen acht gültige Runden mit
wechselnder Reihenfolge auf CPU 2. Die höchste mittlere Taktfrequenz
pro Runde durfte die niedrigste um höchstens 2 % übersteigen. Im
Übrigen galten die Grenzen des Kernvergleichs weiter unten. Die
Tabelle zeigt die paarweise Änderung der CPU-Zeit gegenüber der Basis.
Die drei Serien nutzten die ersten 120, 132 bzw. 144 Bilder. Die
Beispieldecoder dieser Varianten lieferten für die ersten 144 Bilder
beider Filme identische I420-Daten.

| Variante | Bilder | Big Buck Bunny | Tears of Steel |
| --- | ---: | ---: | ---: |
| Nur Intra blockweise begrenzen | 120 | −1,35 % | −1,39 % |
| Blockweise begrenzen und Zuschlag teilen, ohne separate Funktion | 132 | −2,48 % | −1,59 % |
| Patch mit zusätzlicher zeilenweiser Umsortierung | 132 | −1,62 % | −1,92 % |
| Gemeinsame Funktion mit Rundung über die oberen 32 Bit | 132 | +0,25 % | +0,51 % |
| Nur Zuschlag teilen | 144 | −0,06 % | +0,08 % |
| Gemeinsame Funktion und blockweise Begrenzung, bisherige Rundung | 144 | −0,80 % | −0,14 % |
| Patch mit vertikaler statt horizontaler Verknüpfung zuerst | 144 | −3,88 % | −3,09 % |
| Patch mit bisheriger Spiegelreihenfolge | 144 | −3,80 % | −3,15 % |

Die Reihenfolge der beiden Achsen ergab keinen klaren Vorteil. Der
Patch behält die bisherige Reihenfolge bei.

**Decoderkern.** Mit `--steady 2 3500` erfüllten 80 von 86 Paaren die
Vorgaben. Der mittlere Takt beider Prozesse musste mindestens 3,5 GHz
betragen und durfte innerhalb eines Paars um höchstens 1,5 % abweichen.
Weitere Grenzen waren 25 % Systemlast und 10 % Last auf dem zweiten
Hardware-Thread desselben Kerns. Die Mittelwerte lagen bei 3,78 GHz,
10,7 % und 0,5 %. Die Messung umfasst Prozessstart, Einlesen, Zerlegen
und zwei Decodierungen aller Bilder pro Prozess. Jeder Durchgang
verarbeitet 750 Bilder, bei Rauschen 150. Die Änderung und die mediane
absolute Abweichung (MAD) beziehen sich auf die paarweisen
Verhältnisse, die Zeiten auf die Einzelmediane.

| Motiv | CPU µs/Bild Basis → Patch | Änderung paarweise | MAD in Prozentpunkten | Patch schneller |
| --- | ---: | ---: | ---: | ---: |
| Big Buck Bunny | 633,16 → 614,03 | −3,12 % | 0,57 | 16/16 |
| Tears of Steel | 491,41 → 476,62 | −3,00 % | 0,17 | 16/16 |
| SMPTE | 268,38 → 264,99 | −1,41 % | 0,76 | 14/16 |
| Rauschen | 589,21 → 587,45 | −0,30 % | 0,49 | 11/16 |
| Ball | 116,38 → 119,49 | +0,29 % | 4,32 | 8/16 |

Beim Ball streuen die Paarverhältnisse besonders stark. Acht Paare
waren schneller, acht langsamer. Beim Rauschen erreicht nur ein Block
die geänderte Schleife. Beide Kontrollmotive zeigen keinen eindeutigen
Effekt.

**GStreamer-Kette.** Die Arbeitsprozesse aus [playback.py](playback.py)
liefen abwechselnd auf CPU 2 mit denselben Takt- und Lastgrenzen wie
im Kernvergleich. Die Kette verarbeitet 750 Bilder je Durchlauf vom Start
bis EOS. 48 von 55 Paaren erfüllten die Kriterien. Der mittlere Takt lag
bei 3,78 GHz, die Systemlast bei 16,4 % und die Last auf dem zweiten
Hardware-Thread bei 1,2 %. Die Änderung ist der Median der paarweisen
Durchsatzverhältnisse. In Klammern steht die MAD in Prozentpunkten.

| Motiv | Bilder/s Basis → Patch | Durchsatz | CPU µs/Bild Basis → Patch | Spitzen-RSS in KiB Basis → Patch | Patch schneller |
| --- | ---: | ---: | ---: | ---: | ---: |
| Big Buck Bunny | 1.473,0 → 1.508,3 | +2,72 % (0,56) | 678,80 → 662,92 | 41.658 → 41.678 | 12/12 |
| Tears of Steel | 1.856,8 → 1.895,9 | +2,03 % (0,81) | 538,32 → 527,37 | 41.254 → 41.348 | 11/12 |
| SMPTE | 3.194,6 → 3.205,1 | +0,28 % (0,29) | 313,00 → 311,95 | 41.292 → 41.278 | 9/12 |
| Ball | 6.482,2 → 6.476,9 | −0,08 % (0,54) | 154,24 → 154,39 | 41.140 → 41.176 | 4/12 |

Bei den Filmen steigt der Durchsatz in 23 von 24 gültigen Paaren.
Bei SMPTE und Ball liegen die Änderungen innerhalb der Streuung.
Diese Motive erreichen die Quadrantenschleife nur 56.388 bzw. 87.333
Mal pro Sequenz. Die paarweisen Änderungen des Spitzen-RSS bleiben
bei allen vier Motiven kleiner als die jeweilige MAD.

**Erneute Profilierung.** Je 17 zusätzliche Wiedergaben pro Build und
Film bei 997 Hz bestätigen die Richtung der Änderung. Die Tabelle
fasst die Quadrantenschleife und die anschließende Begrenzung zusammen.
Beim Patch zählen auch die Aufrufe von `finish` dazu.

| Film | Basis | Patch | Davon `finish` | Davon Intra-Ausgabe | Davon Inter-Ausgabe |
| --- | ---: | ---: | ---: | ---: | ---: |
| Big Buck Bunny | 839/8.830 (9,50 %) | 662/8.671 (7,63 %) | 4,89 % | 0,55 % | 2,13 % |
| Tears of Steel | 617/7.015 (8,80 %) | 524/6.874 (7,62 %) | 4,84 % | 0,54 % | 2,21 % |

Alle Prozentwerte beziehen sich auf die jeweilige gesamte Kette. Die
größte verbleibende Einzelaufgabe in `finish` ist das Zusammenführen
der Teilsummen mit 162 bzw. 114 Stichproben. Die getrennte Inter-Ausgabe
umfasst das Laden, Begrenzen und Schreiben der Differenzen vor der
Addition zur Bewegungsvorhersage. Sie wäre ein eigener Messpunkt für
einen Versuch, temporäre Schreib- und Lesevorgänge zu sparen.

**Korrektheit.** Der neue Test prüft die vier Vorzeichenkombinationen,
Werte unmittelbar unter, auf und über positiven und negativen Halbstufen
sowie die Addition zweier Viertel. Er berechnet die erwarteten Samples
mit euklidischer Division und Rest. Eine zusätzliche lokale Prüfung
verglich die schmale und die breite Ausgabe mit einer `i128`-Referenz.
Sie prüfte für jede Halbstufe zwischen −8.704 und +8.704 drei Q46-Werte
mit Abstand −1, 0 und +1, jeweils mit dem Beitrag in einer der vier
Gruppen oder auf alle verteilt. Alle 1.044.480 Ergebnisse stimmten.
Die bestehenden Tests vergleichen weiterhin mit dem direkten
zweidimensionalen Q23-Produkt. Alle 3.810 I420-Bilder aus acht
MPEG-1/2-Elementarströmen waren bytegleich zur Basis. Bei vier
Transportströmen stimmten alle 3.000 PTS und SHA-256-Bildprüfsummen
überein. Im Plugin wächst `.text` um 256 Bytes,
`.rodata` bleibt gleich. `intra_block::<false>` reserviert auf x86-64
128 Bytes mehr auf dem Stack. Der Patch benötigt keine Heap-Allokation.

**Kernvergleich wiederholen.** Der [Vergleich](decoder_compare.py)
prüft vor der Zeitmessung per SHA-256, dass die beiden Beispieldecoder
für den gesamten Elementarstrom dieselben I420-Daten liefern. Anschließend
laufen die [Messprozesse](decoder.rs) in wechselnder Reihenfolge.
`--steady` nutzt `taskset`, `/proc/stat` und `scaling_cur_freq` unter Linux.
Bei Überschreitung der Last- oder Taktgrenzen wird das Paar verworfen
und nach einem Warmlauf wiederholt. Python ab 3.11 verwenden und die CPU
sowie die Pfade zu den lokalen Elementarströmen anpassen.

```sh
set -eu
work=$(mktemp -d)
export CARGO_PROFILE_RELEASE_DEBUG=1
for revision in 16a284d HEAD; do
  root="$work/$revision"
  mkdir "$root"
  git archive "$revision" | tar -x -C "$root"
  CARGO_BUILD_BUILD_DIR="$root/build-out" cargo build --locked --release \
    -p mpeg2 --features alloc --lib --example decode \
    --manifest-path "$root/Cargo.toml" --target-dir "$root/target"
  rustc --edition=2024 -O benchmarks/decoder.rs \
    --extern mpeg2="$root/target/release/libmpeg2.rlib" -o "$root/target/release/decoder"
done
python3 benchmarks/decoder_compare.py --rounds 16 --steady 2 3500 \
  "$work/16a284d/target/release" "$work/HEAD/target/release" bbb.m2v steel.m2v
```

#### Vergleich wiederholen

Zusätzlich zu den [Voraussetzungen für M5n](#m5n-wiederholen) werden
`gst-inspect-1.0` und `checksumsink` benötigt. Jeder Build erhält sein
eigenes Plugin-Verzeichnis und eine eigene Registry. `--compare` prüft
zuerst die geladenen Dateien sowie Zeitstempel und SHA-256 je Bild.
Die Messläufe gehen wie oben direkt an `fakesink`. Die Befehle vergleichen
die gemeinsame Quadrantenausgabe mit `16a284d`. Für das 64-Bit-Fenster
im Checkout von `16a284d` die Basis `base=bc62fa3` wählen. Für Variante C
im Checkout von `bc62fa3` die Basis `base=6f14e3b` wählen. Für die
Sparse-IDCT im Checkout von `6f14e3b` die Basis `base=004a229` wählen.
Für den Vergleich der Bewegungskompensation im Checkout von `004a229`
die Basis `base=14a87ee` wählen. Für den IDCT-Vergleich im Checkout
von `14a87ee` die Basis `base=fcec5c0` und für die zweite Serie
`--rounds 24` wählen.
Für den Bitleser-Vergleich
im Checkout von `fcec5c0` die Basis `base=cf7f183` wählen, für den
AC-Vergleich bei `cf7f183` die Basis `base=ed88749`. Für den ersten
Vergleich mit M5o im Checkout von `ed88749` die Werte `base=c85d21c`
und `cpu=6` setzen. Die früheren Messungen liefen mit `--rounds 12`.

```sh
work=$(mktemp -d)
base=16a284d
cpu=2
mkdir "$work/base"
git archive "$base" | tar -x -C "$work/base"
export CARGO_PROFILE_RELEASE_DEBUG=1
cargo build --locked --release -p gst-plugin-mpeg2rs --manifest-path "$work/base/Cargo.toml" --target-dir "$work/base/target"
cargo build --locked --release -p gst-plugin-mpeg2rs --target-dir target
GST_PLUGIN_PATH_1_0="$PWD/target/release" taskset -c "$cpu" /usr/bin/python3 benchmarks/playback.py \
  --compare "$work/base/target/release/libgstmpeg2rs.so" --rounds 12
```

Ohne Eingabedateien erzeugt der Test Ball und SMPTE. Für eigene
Sequenzen lässt sich `--i420 DATEI` mehrfach angeben. Benötigt werden
`rawvideoparse` und pro Datei mindestens 750 vollständige Bilder ohne
Header oder Zeilenpadding (466.560.000 Bytes). Für die Filmmessung
haben wir die jeweilige Initialisierung und die acht Videosegmente in
Reihenfolge zu den lokalen Dateien `$work/bbb.mp4` und `$work/steel.mp4`
zusammengefügt. Mit `skip-to-first` entsteht bei einem späten ersten
Zeitstempel kein künstlicher Vorlauf.
Die Skalierung verwendet eine 16:9-Bildfläche mit nichtquadratischen
Pixeln. I420 enthält selbst keine Metadaten zum Seitenverhältnis.

```sh
for film in bbb steel; do
  gst-launch-1.0 -q filesrc location="$work/$film.mp4" ! qtdemux ! h264parse ! \
    avdec_h264 max-threads=2 ! videorate skip-to-first=true max-closing-segment-duplication-duration=0 ! \
    videoscale ! video/x-raw,format=I420,framerate=25/1,width=720,height=576,pixel-aspect-ratio=64/45 ! \
    filesink location="$work/$film.i420"
done
GST_PLUGIN_PATH_1_0="$PWD/target/release" taskset -c "$cpu" /usr/bin/python3 benchmarks/playback.py \
  --i420 "$work/bbb.i420" --i420 "$work/steel.i420" \
  --compare "$work/base/target/release/libgstmpeg2rs.so" --rounds 12
```

Ohne `--compare` vergleicht dasselbe Skript die drei Wiedergabeketten
mit der Rust- und der libav-Decodierung. Die Umwandlung und die
MPEG-2-Codierung erfolgen jeweils vor der Messung.

Für ein separates CPU-Profil mit `libprofiler.so.0` kann man den
Generator und die Pipeline aus demselben Skript verwenden. Die Profile
bleiben mit dem zugehörigen Build im temporären Verzeichnis. Das Beispiel
misst die Basis. Für den neuen Build `GST_PLUGIN_PATH_1_0` auf
`"$PWD/target/release"` setzen und den Befehl wiederholen.
Die beiden Filme werden nur einbezogen, wenn die I420-Dateien vorliegen.

```sh
GST_PLUGIN_PATH_1_0="$work/base/target/release" CPUPROFILE_FREQUENCY=997 \
  PYTHONPATH=benchmarks taskset -c "$cpu" /usr/bin/python3 - "$work" <<'PY'
import ctypes, os, sys, tempfile
from pathlib import Path
import playback

profiler = ctypes.CDLL("libprofiler.so.0")
work = Path(sys.argv[1])
inputs = [("ball", 40, None), ("smpte", 23, None)]
for name in ("bbb", "steel"):
    raw = work / f"{name}.i420"
    if raw.is_file():
        inputs.append((name, 17, raw))
for name, rounds, raw in inputs:
    folder = Path(tempfile.mkdtemp(prefix=f"{name}-", dir=work))
    print(folder, flush=True)
    path = playback.generate(folder, name, raw)
    playback.play(path, "rust", True)
    if not profiler.ProfilerStart(os.fsencode(folder / "cpu.prof")):
        raise RuntimeError("ProfilerStart failed")
    try:
        for i in range(rounds):
            playback.play(path, "rust", False)
    finally:
        profiler.ProfilerStop()
PY
```

Die Profile lassen sich etwa mit `google-pprof` untersuchen. Für die
Tabelle haben wir die Adressen mit `addr2line -f -C -i` einschließlich
der eingebetteten Aufrufe aufgelöst und pro Stichprobe nur eine
Funktionsgruppe gezählt.

### Live-Quelle, Rückstau und Wiederanlauf

Der [Live-Test](../gstreamer/tests/reference.rs) speist denselben
Transportstrom in eine Datei und in die laufende Pipeline. Alle 50
Bilder bei 352 × 288 und 25 Hz stimmen in der eigenen Kette live und
bei erneuter Wiedergabe bytegenau überein. Die PTS stimmen auch mit
der Referenzkette überein. Beim Pixelvergleich mit libav gelten je
Bild und Ebene höchstens drei Stufen Spitzenfehler und 0,10 mittlerer
absoluter Fehler. Jeder externe Prozess hat ein Zeitlimit von 30 s.

Die [Störungstests](../gstreamer/tests/streams/recovery.rs) prüfen ein
fehlendes TS-Paket, ein falsches Sync-Byte, das Transportfehlerbit und
einen beschädigten Makroblock. Von sechs Bildern entfielen in jedem
Fehlerfall genau das betroffene P-Bild und sein abhängiges Folgebild.
Der nächste unabhängige Einstieg gelang noch vor dem Transportende.
Bei einem Flush mit unvollständigem PES, gepuffertem Parserbild und
verzögertem Decoderbild erschien nach dem Neustart kein altes Bild.

### Dauerlauf und Zeitachsen

Der [Dauerlauf](../gstreamer/tests/endurance.rs) erzeugt fortlaufend
kurze [I/P/B-Gruppen](../gstreamer/tests/endurance/source.rs) bei
720 × 576 und 25 Hz. Der Video-PTS beginnt bei 120 ms und steigt um
40 ms. Auf der Audio-PID folgen nummerierte PES-Marker ab 132 ms im
Abstand von 24 ms. PCR und Zeitstempel überlaufen kurz nach Beginn.
Die Prüfung berechnet beide Sollfolgen unabhängig von den übertragenen
Werten. Sie vergleicht jeden PTS, die Bilddauer, ausgewählte Samples auf
allen drei Bildebenen und jeden Marker. Ein kurzer Test hält abwechselnd
einen Abnehmer an, bis die jeweilige Warteschlange mit sechs Video-
oder zehn Audio-Puffern voll ist. Beide Durchgänge lieferten anschließend
alle 75 Bilder und 125 Marker.

Im beschleunigten Lauf wurden drei Stunden Medienzeit in 56,156 s
verarbeitet. Alle 270.000 Bilder und 450.000 Marker trafen mit den
erwarteten PTS ein. Der Prozess belegte nach 30 s Medienzeit 15.532 KiB,
am Ende 15.540 KiB. Der höchste Messwert lag ebenfalls bei 15.540 KiB.
Der Test liest unter Linux alle 30 s Medienzeit `VmRSS` und erlaubt
nach der ersten Probe höchstens 16 MiB Zuwachs. Kurze Spitzen zwischen
den Messpunkten erfasst er damit nicht.

Ein separater Lauf mit synchronisierten Senken dauerte 120,121 s für
120 s Medienzeit. Alle 3.000 Bilder und 5.000 Marker hatten die erwarteten
PTS. Die größte absolute Differenz zwischen der laufenden Pipeline-Uhr bei
der Übergabe und dem PTS betrug für Video 8,077 ms und für die Marker
7,813 ms. Das sind zwei getrennte Maxima, aus denen sich der zeitliche
Abstand zwischen Ton und Bild bei der Wiedergabe nicht ableiten lässt.
Die Marker prüfen die Synchronität auf Transportebene.

### Zeitversatz mit decodierter Audiospur

Für den Audiolauf dient die lokal installierte Sprachaufnahme
`Front_Center.wav` aus `alsa-utils` 1.2.15.2-1ubuntu1 als Quelle. Der
Test verwendet eine MP2-Fassung mit 60 Blöcken und wiederholt diese
1,44 Sekunden lange Aufnahme. Aufnahme, komprimierte Daten und PCM
bleiben außerhalb des Repositories. Die Ausgabe geht an zwei
synchronisierte GStreamer-Senken. Weder Lautsprecher noch Bildschirm
werden dabei angesteuert.

Der [Teststrom](../gstreamer/tests/endurance/source.rs) enthält pro
Audio-PES einen MPEG-1-Layer-II-Block mit 384 Byte in drei TS-Paketen.
Der [Audiotest](../gstreamer/tests/endurance/audio.rs) vergleicht direkt
nach dem Demuxer jeden komprimierten Block und seinen PTS mit dem
Eingang. Danach liefern `mpegaudioparse` und `avdec_mp2float` je Block
1.152 Mono-Samples im Format F32LE bei 48 kHz. Die Prüfung erwartet
24 ms Dauer, den vorgegebenen PTS und bytegleiche PCM-Daten. Die Referenz
decodiert dieselben Blöcke mit demselben Audiodecoder ohne TS-Verpackung.
Sie berücksichtigt den Filterzustand beim ersten Abspielen und prüft, ob
der zweite und dritte Durchgang übereinstimmen. Das prüft den Transport
durch die Pipeline. Fehler, die der Audiodecoder in beiden Durchläufen
identisch erzeugt, bleiben dabei unerkannt.

Die [Zeitmessung](../gstreamer/tests/endurance/sync.rs) erfasst bei jeder
Übergabe die laufende Zeit derselben Pipeline. Alle 120 ms gehören ein
Videobild und ein Audioblock mit 12 ms Sollversatz zusammen. Bild 3k
und Tonblock 5k bilden ab Index null ein Paar. Die Abweichung ist die
gemessene Audiozeit abzüglich Videozeit und 12 ms. Ein positiver Wert
bedeutet, dass der Audioblock relativ zum Bild später als geplant eintraf.
Die Zuordnung über die Indizes bleibt auch bei vertauschter Reihenfolge
der Rückrufe erhalten.

Für Läufe ab zwei Minuten gelten zwei lokale Stabilitätsgrenzen. Höchstens
0,1 % der Paare dürfen mehr als eine Bilddauer von 40 ms abweichen. Die
Mittelwerte der vorzeichenbehafteten Abweichung in der ersten und letzten
Minute dürfen sich um höchstens 5 ms unterscheiden. Die Zeitstempel der
Medien selbst müssen durchgehend exakt stimmen. Einzelne verspätete
Übergaben außerhalb der Paare erscheinen im Maximum je Spur. Die Prüfung
misst die Übergabe an die Senken. Gerätelatenzen, die Synchronität der
tatsächlichen Wiedergabe am Bildschirm und die inhaltliche Zuordnung von
Sprache und Mundbewegungen liegen außerhalb dieser Messung.

### Ergebnisse der zweistündigen Echtzeitläufe

Beide Läufe liefen parallel in getrennten Prozessen unter Linux. Jede
Pipeline lieferte 180.000 Videobilder und 300.000 Einheiten auf der
Audio-PID. Alle Medienzeitstempel und geprüften Bildwerte stimmten.
Beim Sprachtest waren alle 345.600.000 decodierten Mono-Samples bytegleich
zur direkten Decodierung. Es gab keinen Stillstand. Der RSS blieb in
beiden Prozessen innerhalb der lokalen Grenze von 16 MiB Zuwachs.

| Messung | Kontrolllauf mit Markern | Lauf mit MP2-Sprache |
| --- | ---: | ---: |
| Laufzeit für 7.200 s Medienzeit | 7.200,123 s | 7.200,135 s |
| RSS nach 30 s / am Ende / höchster Messwert | 15.528 / 15.544 / 15.544 KiB | 56.824 / 56.844 / 56.844 KiB |
| Größte absolute Abweichung der Videoübergabe vom PTS | 47,079 ms | 43,127 ms |
| Größte absolute Abweichung der Marker- oder Tonübergabe vom PTS | 69,328 ms | 41,340 ms |

Im Sprachtest betrug die größte absolute Abweichung der **60.000 Paare**
vom vorgegebenen Bild-Ton-Versatz 25,775 ms. Kein Paar überschritt 40 ms.
Der Mittelwert lag in der ersten Minute bei −0,375 µs und in der letzten
bei −0,927 µs. Die Änderung betrug damit −0,552 µs. Einzelne Puffer
beider Spuren trafen mehr als 40 ms von ihrem jeweiligen PTS entfernt
ein. Solche Spitzen und der relative Versatz eines Paares sind
unterschiedliche Messgrößen. Für den Kontrolllauf mit Markern aus
`7a64aff` liegen nur die Einzelmaxima vor.

Der Messpunkt vor dem Audioparser kam nach Start des Echtzeitlaufs
hinzu. In einer gesonderten beschleunigten Gegenprobe über dieselben
zwei Stunden Medienzeit stimmten alle 300.000 komprimierten Blöcke
und ihre PTS bereits am Demuxerausgang. Die PCM-Prüfung bestand
erneut. Ein weiterer synchronisierter Lauf mit diesem Messpunkt über
120 s erfasste 1.000 Paare mit höchstens 0,234 ms Abweichung.

### M5n wiederholen

Die kurzen Rückstau- und Störungstests laufen im Workspace. Der
Live-Vergleich benötigt die externen GStreamer-Werkzeuge und Plugins
aus der [README](../README.md#gstreamer-plugin). Für den Durchsatztest
braucht man zusätzlich Python mit PyGObject, die GStreamer-Typbibliothek
und `taskset`. CPU 6 durch einen verfügbaren logischen Prozessor ersetzen.

```sh
cargo build --locked --release -p gst-plugin-mpeg2rs
cargo test --locked -p gst-plugin-mpeg2rs --test streams --test endurance
cargo test --locked --release -p gst-plugin-mpeg2rs --test reference live_input -- --ignored
GST_PLUGIN_PATH_1_0="$PWD/target/release" taskset -c 6 /usr/bin/python3 benchmarks/playback.py
MPEG2_PLAYBACK_SECONDS=10800 cargo test --locked --release -p gst-plugin-mpeg2rs --test endurance sustained_sd_playback -- --exact --ignored --nocapture
MPEG2_PLAYBACK_SECONDS=120 MPEG2_PLAYBACK_SYNC=1 cargo test --locked --release -p gst-plugin-mpeg2rs --test endurance sustained_sd_playback -- --exact --ignored --nocapture
```

`MPEG2_PLAYBACK_SECONDS` ist ein Vielfaches von drei zwischen 3 und
86.400, Vorgabe 60. `MPEG2_PLAYBACK_SYNC=1` synchronisiert beide
Senken mit der Systemuhr. Ohne `MPEG2_PLAYBACK_MP2` verwendet der Test
Marker. Mit dieser Variablen erwartet er eine lokale MP2-Datei ohne
Tags mit 5 bis 500 vollständigen Blöcken, mono, 48 kHz, 128 kbit/s,
ohne Padding und mit wechselndem PCM-Inhalt. Für die ALSA-Sprachprobe
werden zusätzlich `wavparse`, `avenc_mp2`, `mpegaudioparse` und
`avdec_mp2float` benötigt. Der folgende Aufruf läuft zwei Stunden.

```sh
work=$(mktemp -d)
gst-launch-1.0 -q filesrc location=/usr/share/sounds/alsa/Front_Center.wav ! \
  wavparse ! avenc_mp2 bitrate=128000 ! filesink location="$work/voice.mp2"
MPEG2_PLAYBACK_SECONDS=7200 MPEG2_PLAYBACK_SYNC=1 MPEG2_PLAYBACK_MP2="$work/voice.mp2" \
  cargo test --locked --release -p gst-plugin-mpeg2rs --test endurance \
  sustained_sd_playback -- --exact --ignored --nocapture
```

Mit `MPEG2_PLAYBACK_SYNC=0` prüft derselbe Aufruf die komplette Medienzeit
beschleunigt, ohne das Zeitverhalten der Senken zu bewerten.

## Wiederholen

Im Projektstamm unter Linux mit Rust, GStreamer samt Entwicklungsdateien,
GstCheck, libav, den üblichen GStreamer-Plugins und Python mit PyGObject.
Die folgenden Befehle verwenden CPU 2 und für M5a bis M5c CPU 6.
Die generierten Daten bleiben im
angezeigten temporären Verzeichnis. Andere Encoder-Versionen können
abweichende Bitströme erzeugen.

```sh
set -eu
work=$(mktemp -d)
echo "$work"
gst-launch-1.0 -q videotestsrc num-buffers=1500 pattern=snow ! \
  video/x-raw,format=I420,width=352,height=288,framerate=25/1 ! \
  avenc_mpeg2video bitrate=6000000 ! mpegvideoparse ! mpegtsmux ! \
  filesink location="$work/a.ts"
gst-launch-1.0 -q videotestsrc num-buffers=750 pattern=smpte ! \
  video/x-raw,format=I420,width=720,height=576,framerate=25/1 ! \
  avenc_mpeg2video bitrate=5000000 max-bframes=2 gop-size=12 ! \
  mpegvideoparse ! mpegtsmux ! filesink location="$work/b.ts"

cargo build --release --locked -p gst-plugin-mpeg2rs
cargo build --release --locked --manifest-path benchmarks/Cargo.toml --bins --examples
export GST_PLUGIN_PATH_1_0="$PWD/target/release"
bin=benchmarks/target/release
for clip in a b; do
  gst-launch-1.0 -q filesrc location="$work/$clip.ts" ! tsdemux ! \
    filesink location="$work/$clip.m2v"
  taskset -c 2 "$bin/mpeg2-comparison" "$work/$clip.ts" "$work/$clip.m2v"
  taskset -c 2 "$bin/examples/push" "$work/$clip.ts"
  MPEG2_VIDEO_SAMPLE="$work/$clip.m2v" taskset -c 2 cargo bench --locked --bench video
  taskset -c 2 python3 benchmarks/pipelines.py --video "$work/$clip.m2v"
  taskset -c 2 python3 benchmarks/parser_stages.py "$work/$clip.m2v"
  taskset -c 2 python3 benchmarks/variants.py --video-rss "$work/$clip.m2v" target/release
done
taskset -c 2 "$bin/examples/parser_harness" "$work/a.m2v" "$work/b.m2v"
taskset -c 2 python3 benchmarks/pipelines.py "$work/a.ts"
gst-launch-1.0 -q filesrc location="$work/a.m2v" ! mpegvideoparse ! \
  avdec_mpeg2video max-threads=1 ! video/x-raw,format=I420 ! \
  filesink location="$work/ref.yuv"
for decoder in avdec filmcraft oxideav; do
  taskset -c 2 "$bin/examples/video" "$decoder" "$work/a.m2v" "$work/ref.yuv" 5
done

gst-launch-1.0 -q videotestsrc num-buffers=150 pattern=snow ! \
  video/x-raw,format=I420,width=352,height=288,framerate=25/1 ! \
  avenc_mpeg2video bitrate=8000000 max-bframes=0 gop-size=1 ! \
  filesink location="$work/intra.m2v"
gst-launch-1.0 -q filesrc location="$work/intra.m2v" ! mpegvideoparse ! \
  avdec_mpeg2video max-threads=1 ! video/x-raw,format=I420 ! \
  filesink location="$work/intra.yuv"
for decoder in mpeg2 avdec filmcraft oxideav; do
  /usr/bin/time -f 'peak_rss_kib=%M' taskset -c 6 "$bin/examples/video" \
    "$decoder" "$work/intra.m2v" "$work/intra.yuv" 7
done

for label in ip ipb; do
  bframes=0
  if test "$label" = ipb; then bframes=2; fi
  gst-launch-1.0 -q videotestsrc num-buffers=300 pattern=smpte horizontal-speed=3 ! \
    video/x-raw,format=I420,width=352,height=288,framerate=25/1 ! \
    avenc_mpeg2video bitrate=2000000 max-bframes="$bframes" gop-size=20 ! \
    filesink location="$work/$label.m2v"
  gst-launch-1.0 -q filesrc location="$work/$label.m2v" ! mpegvideoparse ! \
    avdec_mpeg2video max-threads=1 ! video/x-raw,format=I420 ! \
    filesink location="$work/$label.yuv"
  for order in 'mpeg2 avdec filmcraft oxideav' 'avdec oxideav mpeg2 filmcraft' \
               'filmcraft mpeg2 oxideav avdec'; do
    for decoder in $order; do
      /usr/bin/time -f 'peak_rss_kib=%M cpu=%P' taskset -c 6 "$bin/examples/video" \
        "$decoder" "$work/$label.m2v" "$work/$label.yuv" 7
    done
  done
done
```

Mit demselben Arbeitsverzeichnis den M5d-Strom erzeugen und prüfen.
Für den direkten Vergleich die vor dem Umbau gebaute M5c-Binärdatei
und die aktuelle Version abwechselnd auf `ipb.m2v` laufen lassen.

```sh
gst-launch-1.0 -q videotestsrc num-buffers=600 pattern=smpte horizontal-speed=3 ! \
  video/x-raw,format=I420,width=352,height=288,framerate=50/1 ! \
  interlace field-pattern=1:1 top-field-first=true ! \
  video/x-raw,format=I420,width=352,height=288,interlace-mode=interleaved ! \
  avenc_mpeg2video flags=ildct+ilme bitrate=2000000 max-bframes=2 gop-size=20 ! \
  filesink location="$work/inter.m2v"
gst-launch-1.0 -q filesrc location="$work/inter.m2v" ! mpegvideoparse ! \
  avdec_mpeg2video max-threads=1 ! video/x-raw,format=I420 ! \
  filesink location="$work/inter.yuv"
for decoder in mpeg2 avdec; do
  /usr/bin/time -f 'peak_rss_kib=%M cpu=%P' taskset -c 6 "$bin/examples/video" \
    "$decoder" "$work/inter.m2v" "$work/inter.yuv" 7
done
```

Für die direkten Vorher-Nachher-Messungen im selben Terminal M3 aus
Git in das temporäre Verzeichnis exportieren. Der Rust-Vergleich braucht
keine weiteren Crates. Der Speichervergleich verwendet GNU time.

```sh
mkdir "$work/m3"
git archive 74ae898 | tar x -C "$work/m3"
cargo build --locked --release --manifest-path "$work/m3/Cargo.toml" \
  --target-dir "$work/m3/target" -p gst-plugin-mpeg2rs
rustc --edition=2024 -O --crate-name mpeg2_m3 --crate-type rlib \
  --cfg 'feature="alloc"' "$work/m3/src/lib.rs" -o "$work/libmpeg2_m3.rlib"
rustc --edition=2024 -O --crate-name mpeg2_m31 --crate-type rlib \
  --cfg 'feature="alloc"' src/lib.rs -o "$work/libmpeg2_m31.rlib"
rustc --edition=2024 -O benchmarks/direct.rs \
  --extern mpeg2_m3="$work/libmpeg2_m3.rlib" \
  --extern mpeg2_m31="$work/libmpeg2_m31.rlib" -o "$work/direct"
for clip in a b; do
  taskset -c 2 "$work/direct" "$work/$clip.ts" "$work/$clip.m2v" 15
  taskset -c 2 python3 benchmarks/variants.py "$work/$clip.ts" \
    "$work/m3/target/release" target/release
  taskset -c 2 python3 benchmarks/variants.py --rss "$work/$clip.ts" \
    "$work/m3/target/release" target/release
done
```
