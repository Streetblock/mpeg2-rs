# Roadmap für mpeg2-rs

**Stand 25. Dezember 2026.** Der eigene Demuxer trennt in GStreamer die
Video- und Audiospuren einer Aufnahme. Unser Videoparser liefert die
codierten Bilder an den Decoder. Der Rust-Decoder rekonstruiert I-, P- und
B-Bilder als Vollbilder oder Halbbildpaare und unterstützt MPEG-1 einschließlich
reiner D-Bild-Sequenzen. M5g ermöglicht den Wiedereinstieg über schrittweise
Intra-Aktualisierung. M5h prüft die Prädiktionszähler pro Makroblock.
M5i prüft die IDCT mit eigenen Testblöcken und einer rechnerischen Fehlergrenze.
M5j prüft die Belegung des Videopuffers und die Eingangsrate getrennt.
M5k trennt die Decoderbewertung von den Eingabebefunden. M5l vergleicht
die Bildrekonstruktion mit kontrollierten Referenzbildern. M5m misst,
wann GStreamer die Bilder freigibt und wann die synchronisierte Senke
sie übernimmt. Die Feldreihenfolge und Wiederholungen werden mitgeprüft.
Der Standardmodus decodiert 42 der 43 regulären Prüfströme. Mit dem
optionalen Wiedergabemodus von M5f läuft auch LEP 11 durch.
Die [Abnahme des Decoders](benchmarks/CONFORMANCE.md#abnahme-des-decoders)
und die [Bewertung der Eingabeströme](benchmarks/CONFORMANCE.md#abnahme-der-eingabeströme)
haben getrennte Prüfkriterien. Der formale Nachweis bleibt offen.
**M5n** hat die lokalen Stabilitätsprüfungen einschließlich zweier
zweistündiger Echtzeitläufe bestanden. **M5o** bereitet `mpeg2 0.2.0`
vor. Die CI prüft die Wiedergabe mit zwei GStreamer-Versionen.
Die Freigabe auf crates.io steht noch aus. Als nächster
Entwicklungsschritt folgt der Encoder für I-Bilder.

Das erste gemeinsame Ziel ist **MPEG-2 Video im Main Profile @ Main Level
(MP@ML) über MPEG-2 Transport Stream**. Es umfasst progressives und
zeilensprungcodiertes SD-Video mit 4:2:0-Farbabtastung. Audio führen wir
als eigene Spur durch die Pipeline. Ein eigener Audiocodec wäre ein
separates Vorhaben. Die Abdeckung weiterer Profile folgt unten.

## Reihenfolge

| Etappe | Ergebnis | Voraussetzung |
| --- | --- | --- |
| M0 · vorhanden | Einzelnes Paket lesen und PID ermitteln | – |
| M1 · umgesetzt | TS-Pakete in einem beliebig aufgeteilten Datenstrom finden und prüfen | M0 |
| M2 · umgesetzt | Programme auswählen und Elementarströme mit Zeitstempeln ausgeben | M1 |
| M3 · umgesetzt | Erstes GStreamer-Plugin mit eigenem TS-Demuxer | M2 |
| M3.1 · umgesetzt | TS-Paketfolgen gemeinsam verarbeiten und den Durchsatz des Demuxers messen | M3 |
| M4 · umgesetzt | MPEG-2-Videobilder erkennen und als Parser-Element ausgeben | Kern ab M1, Plugin-Gerüst aus M3 |
| M5a–m · formale Abnahme offen | SD-Video decodieren und in GStreamer anzeigen | M4 |
| M5n · lokal bestanden | Live-Wiedergabe, Dauerbetrieb und Wiederanlauf prüfen | M3–M5m |
| M5o · umgesetzt | Öffentliche CI, API-Prüfung und Vorbereitung von `mpeg2 0.2.0` | M5n |
| M6a–d · vorbereitet | Rohbilder als MPEG-2-Video codieren | Rekonstruktion aus M5 |
| M7 | Video- und Audiospuren in TS verpacken | M2 und M3, unabhängig vom eigenen Encoder testbar |
| M8 | Durchgängige Aufnahme und Wiedergabe für MP@ML freigeben | M3–M7 |

Die praktische Wiedergabeprüfung zieht einen Teil von M8 vor. Der
formale Normabgleich läuft weiter, sobald die benötigten Vorgaben und
Referenzen vorliegen. Er bleibt Voraussetzung für eine Konformitätsaussage.
Bis M8 stehen SD-Wiedergabe und Aufnahme im Vordergrund. SIMD und andere
gezielte Optimierungen folgen einem nachgewiesenen Engpass. HD, 4:2:2
und MP4 bleiben spätere Ausbaustufen.

**Architektur.** Transport, Videosyntax und Bildverarbeitung bekommen
getrennte Rust-APIs. Der `no_std`-Kern verarbeitet geliehene Eingabedaten.
Zustandsbehaftete Komponenten melden, wie viel sie verarbeitet haben, wann
sie mehr Daten benötigen und wie sich gepufferte Ausgaben am Ende abrufen
lassen. Der Aufrufer kann den Zustand bei einem Sprung verwerfen. Für
Bildpuffer ist `alloc` vorgesehen. GStreamer-Typen, Threads und E/A bleiben
in den Adaptern mit `std`.

## Ausgangspunkt und nächste Änderungen

[`Packet`](src/ts.rs) prüft Länge und Sync-Byte und gibt eine Sicht auf das
TS-Paket zurück. Die [Feldzugriffe](src/ts/fields.rs) prüfen die innere
Struktur. Der eigene [Synchronisierer](src/ts/sync.rs) erkennt 188-, 192-
und 204-Byte-Frames. Er meldet Lücken und korrigiert keine Paritätsfehler.
Die [Tests](tests/sync.rs) prüfen alle Trennstellen der Testströme und den
Wiederanlauf. Die [Benchmarks](README.md#benchmark) messen PID-Zugriff
und Synchronisierung getrennt.

### M1 · Paketparser und Synchronisierung

- [x] **Header ergänzen.** Transportfehler, Start einer Nutzdateneinheit,
  Priorität, Verschlüsselung, Adaptionsfeldsteuerung und Kontinuitätszähler
  auslesen. Die bisherige Bedeutung von `Packet::parse` beibehalten.
- [x] **Nutzdaten abgrenzen.** Adaptionsfeld, PCR und Diskontinuität sicher
  lesen. Reservierte Werte, ein zu langes Feld, ein Paket ohne Nutzdaten und
  ein leeres Feld getrennt testen. Nur geprüfte Teilbereiche zurückgeben.
- [x] **Paketgrenzen finden.** Feste und automatisch erkannte Paketlängen
  anbieten. Sync-Kandidaten über mehrere Pakete bestätigen. Den Restpuffer
  begrenzen, verworfene Bytes melden und das Verhalten bei kurzen Eingaben
  und am Streamende festlegen.
- [x] **Beispiel umstellen.** [`pids`](examples/pids.rs) auf die eigene Synchronisierung umstellen.
  `mpeg-ts` und `mpeg2ts-reader` als Vergleich in Tests und Benchmarks behalten.

**Abnahme für M1**

Derselbe Strom ergibt bei jeder einzelnen Trennstelle und
bei zufälligen Blockgrößen dieselben Paketbytes, PIDs und Offsets. Tests
decken falsche Sync-Bytes in Nutzdaten, Byteverlust und abgebrochene Enden ab.
Der Einzelpaketparser bleibt kopierfrei und ohne Heap nutzbar.

### M2 · Programme, Nutzdaten und Zeit

Der [Demuxer](src/ts/demux.rs) nutzt das optionale Feature `alloc`. Er
verwaltet bis zu 256 Programme und verarbeitet bis zu 64 Spuren eines
ausgewählten Programms. Der [PES-Assembler](src/ts/pes.rs) ist auch ohne
Heap einzeln nutzbar. Das [Beispiel](examples/demux.rs) zeigt die Auswahl
und Extraktion einer Spur.

- [x] Kontinuität je PID verfolgen. Duplikate, reine Adaptionspakete, Lücken,
   signalisierte Sprünge und verschlüsselte Nutzdaten unterscheiden.
- [x] PSI-Abschnitte über Paketgrenzen zusammenfügen. Pointer, Länge, CRC,
   Version und Vollständigkeit prüfen. PAT und PMT auch beim Wechsel eines
   Programms konsistent aktualisieren.
- [x] PES-Header und Nutzdaten inkrementell ausgeben, auch bei unbekannter
   PES-Länge. PCR, PTS und DTS getrennt führen. 33-Bit-Überläufe der
   Zeitstempel von echten Sprüngen unterscheiden. Für das letzte PES
   einen expliziten Abschluss vorsehen.

**Abnahme für M2**

Die [Integrationstests](tests/demux.rs) prüfen zwei Programme mit Video und
Audio, die bytegenaue Ausgabe, isolierte Paketverluste, Tabellenwechsel und
den 33-Bit-Überlauf. Nach einem PMT-Wechsel erscheinen keine Daten mehr auf
entfernten Spuren. Der [GStreamer-Vergleich](tests/gstreamer.rs) prüft
zusätzlich MPEG-2-Videodaten und Präsentationszeiten gegen `tsdemux`.

### M3 · Erstes GStreamer-Plugin

Das separate Rust-Paket `gst-plugin-mpeg2rs` bindet den Kern über die
GStreamer-Rust-Bindings an. Das Element `rsmpeg2tsdemux` hat einen TS-Eingang
und dynamische Ausgänge für erkannte Audio- und Videospuren. Die
[Bauanleitung](README.md#gstreamer-plugin) beschreibt Abhängigkeiten,
Programmwahl, Puffergrenzen und die bisher unterstützten Streamtypen.

- [x] Dateien und Live-Eingaben im Push-Modus verarbeiten. Bei EOS das letzte
  PES abschließen. Beim Flush angefangene Pakete verwerfen.
- [x] Programme während der Wiedergabe umschalten und auf PMT-Wechsel
  reagieren. Das Ende einer Spur darf andere Spuren nicht abschneiden.
- [x] Bei zurückspulbaren Dateien vorwärts und rückwärts zu einer Zeit
  springen. Für den ersten Stand lesen wir ab Byte null und lassen den
  Decoder die Bilder vor dem Ziel verarbeiten. Ein Index für schnelle
  Sprünge in langen Aufnahmen steht noch aus.

**Abnahme für M3**

Der [Pipeline-Test](gstreamer/tests/reference.rs) prüft den Pfad des Plugins
mit `gst-inspect-1.0`. Im [Referenzlauf](#referenzlauf) ersetzen wir nur
[`tsdemux`](https://gstreamer.freedesktop.org/documentation/mpegtsdemux/tsdemux.html).
Alle 25 Bilder und ihre Präsentationszeiten stimmen überein. Zwei Zeitsprünge
liefern die erwarteten Bilder. Der Live-Test vergleicht 50 decodierte Bilder
mit dem parallel aufgezeichneten Strom. Die [GstHarness-Tests](gstreamer/tests/streams.rs)
prüfen unter anderem beide Spuren, unverbundene Ausgänge, Programmwechsel,
Flush, Neustart, Zeitversatz ohne PCR und den Wiederanlauf nach einem zu
großen PES. Die Plugin-Tests liefen unter Linux mit GStreamer 1.28.2.

### M3.1 · Durchsatz und Duplikaterkennung

Der Demuxer nimmt mit `push_packets` bereits ausgerichtete Pakete entgegen.
`feed` und `finish_stream` verbinden ihn mit dem Synchronisierer. Das Plugin
und das Kommandozeilenbeispiel nutzen diese Schnittstelle. Reguläre
Fortsetzungen desselben PES verwenden die gewählte Spur weiter. Für die
Duplikatprüfung reicht am Ende jeder solchen Folge eine Kopie. Bei
Zählersprüngen, Adaptionsfeldern, neuen Headern und PES-Enden greift
die vollständige Prüfung.

**Abnahme für M3.1**

Die [Demuxer-Tests](tests/demux.rs) vergleichen Einzelpakete, Paketblöcke
und beliebig geteilte Eingaben bis zum Dateiende. Sie prüfen insbesondere
Duplikate an Blockgrenzen, ungültige Pakete, PMT-Wechsel und Paketverluste.
Der [Messbericht](benchmarks/README.md) vergleicht M3, M3.1,
`mpeg2ts-reader` und `tsdemux`. Die Rust-Bibliothek bleibt eigenständig.
Vor allgemeinen Leistungsaussagen sind weitere Live- und Mehrprogrammtests nötig.

### M4 · Videoparser

Der [Videoparser](src/video.rs) findet Bildgrenzen unabhängig von PES und
Eingabepuffern. Der [Bitleser](src/video/syntax.rs) prüft die Header von
Sequenz, Bildgruppe, Bild und Slices sowie die Sequenz-, Anzeige- und
Bildcodierungserweiterungen. Der Aufrufer hält die Eingabe bis zur Ausgabe
oder Verwerfung. Pro Bild gelten höchstens 16 MiB und vier weitere Bytes
für die Startcodesuche. Der Kern benötigt weder Heap noch `std`.

[`rsmpeg2videoparse`](gstreamer/src/video.rs) nutzt
[`GstBaseParse`](https://gstreamer.freedesktop.org/documentation/base/gstbaseparse.html)
für Pufferung und Ausgabe. Es meldet Auflösung, Pixelseitenverhältnis,
Bildrate, Interlace-Modus und bekannte Profil-, Level- und Farbangaben.
Halbbilder und Wiederholungen beeinflussen Flags und Dauer. Der Parser
braucht Sequenzheader im Datenstrom und unterstützt keine skalierbaren
Sequenzen. Er prüft die Bildabgrenzung und die Slice-Header. Abbrüche
mitten in einem Makroblock kann erst der Decoder zuverlässig erkennen.

**Abnahme für M4**

Der [Referenztest](gstreamer/tests/reference.rs) tauscht im zweiten Schritt allein
[`mpegvideoparse`](https://gstreamer.freedesktop.org/documentation/videoparsersbad/mpegvideoparse.html)
vor `avdec_mpeg2video` aus. Bei 25 I-, P- und B-Bildern stimmen I420-Daten
und Präsentationszeiten überein. Auch zwei Zeitsprünge und 50 Bilder
aus einem Live-Strom stimmen mit der Referenz überein.
Weitere 16 Bilder mit einem Wechsel von
192 × 128 auf 192 × 160 liefern bei sieben Bytes pro Eingabe dieselben
Pixel, auch am Dateiende ohne Sequenzendcode.

Die [Kerntests](tests/video.rs) und [Plugin-Tests](gstreamer/tests/video_parse.rs)
prüfen geteilte Startcodes, mehrere Bilder pro Eingabe, unbekannte
Erweiterungen, beschädigte Header, Zeitstempel an der Bildgrenze und Flush.
Nur abgegrenzte Bilder mit den Pflichterweiterungen und mindestens einem
Slice gelangen als `parsed=true` zum Decoder. Der [Messbericht](benchmarks/README.md)
vergleicht Bildgrenzen, Nutzdaten, Durchsatz und Speicherbedarf.

### M5 · Decoder bis Main Profile @ Main Level

| Schritt | Implementierung | Nachweis |
| --- | --- | --- |
| 5a · umgesetzt | I-Bilder, variable Codelängen, DC-Prädiktion, Koeffizienten, Scanreihenfolge, inverse Quantisierung, Mismatch Control und IDCT | Bekannte Blöcke und Intra-Sequenzen gegen Sollwerte prüfen |
| 5b · umgesetzt | P-Bilder, Bewegungsvektoren, Halbpixelinterpolation, übersprungene Makroblöcke und Referenzbilder | Bewegte Motive und Bildränder ohne zunehmende Abweichungen rekonstruieren |
| 5c · umgesetzt | B-Bilder, bidirektionale Prädiktion, offene und geschlossene GOPs, verzögerte Ausgabe | Bildzahl, Präsentationsreihenfolge und letzte gepufferte Referenz nach Streamende prüfen |
| 5d · umgesetzt | Bild- und Halbbildcodierung, Field-DCT, Feldprädiktion, 16×8, Dual Prime, Wiederholungsflags | 576i/25 und 480i/29,97 mit beiden Feldreihenfolgen und Sequenzwechseln prüfen |
| 5e · umgesetzt | MPEG-1 I/P/B und D-Bild-Sequenzen im Kern und Plugin | Eigene Vektoren, GStreamer und lokale Referenzläufe vergleichen |
| 5f · umgesetzt | Reservierte Seitenverhältnisse optional zulassen, Nullfüllung nach Sequenzende im Plugin behandeln | Alle 16 Codes, I/P/B-Ausgabe und beide Parserpfade prüfen |
| 5g · umgesetzt | Schrittweise Intra-Aktualisierung nach Einstieg oder Referenzverlust | Nur vollständige Bilder freigeben, Bildwerte und Zeitstempel nach Wiederaufnahme prüfen |
| 5h · umgesetzt | Optionale Prädiktionszähler je Makroblock | Grenzfälle 131 und 132 sowie Wechsel zwischen Voll- und Halbbildern prüfen |
| 5i · Normabgleich offen | Genauigkeit der inversen diskreten Kosinustransformation (IDCT) | Fehlergrenze, DC-Fälle und acht Millionen Testblöcke geprüft. Anhänge A und B von ISO/IEC 23002-1 vollständig abgleichen |
| 5j · umgesetzt | Videopuffer und Eingangsrate getrennt berechnen | Grenzfälle für die Pufferbelegung, Zeitquantisierung und unterschiedliche Anfangsintervalle prüfen |
| 5k · umgesetzt | Decoder und Eingaben unabhängig bewerten | Standardmodus, Wiedergabeoption, Bildvergleich, Makroblocklängen und Eingabebefunde getrennt protokollieren |
| 5l · lokaler Vergleich umgesetzt | Statische Rechengenauigkeit bei identischen Referenzbildern | Zweiter Rechenweg für Prädiktion, inverse Quantisierung und IDCT. Unabhängige vollständige Referenz und Normabgleich bleiben offen. |
| 5m · lokale Prüfung umgesetzt | Dynamische Ausgabe bei kontrollierter Zufuhr, Bildzeiten und Feldfolge | Testuhr, synchronisierte GStreamer-Senke und Zeitprüfung der 43 lokalen Ströme. Normative Messbedingungen und Toleranzen bleiben offen. |
| 5n · lokal bestanden | Stabilität der vollständigen Wiedergabekette | Live-Test, Zeitversatz mit decodiertem MP2-Ton, Dauerbetrieb, Rückstau, Paketverlust und Neustart |
| 5o · umgesetzt | Automatisierte Tests und API-Prüfung | Probelauf für `mpeg2 0.2.0` und GitHub Actions |

**M5a · I-Bilder**

Der [Intra-Decoder](src/video/decoder.rs) verwendet einen wiederverwendbaren
Bildpuffer mit getrennten Zeilenabständen und sichtbaren Abmessungen für
Y, Cb und Cr. Die [VLCs](src/video/decoder/vlc.rs) und die
[Blockrekonstruktion](src/video/decoder/transform.rs) folgen H.262, Kapitel 6
und 7 und den Anhängen A und B. Unterstützt sind nicht skalierbare
4:2:0-Vollbilder mit geraden Abmessungen bis 720 × 576, einschließlich
Field-DCT innerhalb eines Vollbilds.

[`rsmpeg2videodec`](gstreamer/src/decoder.rs) gibt I420 über
[`GstVideoDecoder`](https://gstreamer.freedesktop.org/documentation/video/gstvideodecoder.html)
aus. Die [Kerntests](tests/intra.rs) prüfen DC-Prädiktion, Matrixwechsel,
fehlende Makroblöcke und Wiederanlauf. Die [Referenztests](gstreamer/tests/reference.rs)
vergleichen drei Intra-Transportströme und einen Auflösungswechsel mit
libav. Die Zeitstempel der 36 Bilder aus TS stimmen überein. Alle
geprüften Samplewerte weichen höchstens um eine Stufe ab. Diese lokale
Regressionsgrenze ist kein allgemeiner Konformitätsnachweis.

**M5b · P-Bilder**

Der [Decoder](src/video/decoder.rs) wechselt zwischen zwei Bildpuffern.
`IntraDecoder` steht für reine I-Bilder weiter zur Verfügung. Die
[Bewegungskompensation](src/video/decoder/motion.rs) liest ganz- und
halbzahlige Positionen aus dem letzten vollständigen Referenzbild.
Für P-Bilder unterstützt der Decoder Vollbildprädiktion, übersprungene
Makroblöcke mit Nullvektor und vorzeichenbehaftete Restwerte.
[Tests](tests/prediction.rs) prüfen unter anderem Prädiktoren an
Slice-Grenzen, Quantisierungsmatrizen, Bildränder und die Erholung nach
Referenzverlust.

Der [direkte Vergleich](tests/prediction_reference.rs) mit libav prüft
zwei generierte Sequenzen mit zusammen 6 I- und 114 P-Bildern. Die
[Plugin-Tests](gstreamer/tests/reference.rs) vergleichen zwei weitere
Transportströme mit 4 I- und 96 P-Bildern. Alle 100 Präsentationszeitstempel
stimmten überein. In beiden Vergleichen wich kein sichtbarer Samplewert
um mehr als zwei Stufen ab. Die Tests begrenzen zusätzlich die mittlere
absolute Abweichung jeder Ebene jedes Bilds auf 0,10. Die Werte gelten
für diese Testströme. Der [Messbericht](benchmarks/README.md#videodecoder)
enthält Durchsatz, Speicherbedarf und Decodierzeiten.

Bei einem beschädigten Referenzbild
oder einer Lücke wartet das Plugin auf ein unabhängig decodierbares Bild.
Nach Flush und Diskontinuität benötigt es einen neuen Sequenzheader.

**M5c · B-Bilder und Präsentationsreihenfolge**

[`Decoder`](src/video/decoder.rs) liefert I-, P- und B-Bilder in
Codierreihenfolge. [`DisplayDecoder<T>`](src/video/decoder/display.rs)
ordnet die Ausgabe für die Wiedergabe. Er gibt jedes Bild mit der
zugehörigen Kennung oder dem ursprünglichen Zeitstempel zurück. Die
zwei Referenzbilder bleiben während der Rekonstruktion eines B-Bilds
unverändert. Erst bei Bedarf kommt ein dritter Puffer hinzu. Ein
abschließendes `drain()` liefert die letzte ausstehende Referenz genau
einmal. Bei `low_delay` entfällt die Umsortierung.

Die [Kerntests](tests/bidirectional.rs) prüfen Vorwärts-, Rückwärts- und
bidirektionale Prädiktion, Rundung, ausgelassene Makroblöcke, beschädigte
Slices, GOP-Grenzen, `broken_link` und den Überlauf von `temporal_reference`.
Beim Einstieg in eine offene GOP fehlen mitunter frühere Referenzen.
Rückwärts oder ausschließlich intra codierte B-Bilder bleiben decodierbar.
Der [libav-Vergleich](tests/prediction_reference.rs) prüft 120 Bilder mit
75 B-Bildern und den erneuten Einstieg in die zweite GOP. Der offene
Teststrom verlor beim Einstieg genau die beiden auf die vorherige GOP
angewiesenen Bilder. Der geschlossene Teststrom lieferte alle Bilder.

Das [GStreamer-Element](gstreamer/src/decoder.rs) ordnet die Ausgabe über
die ursprünglichen Frame-Nummern zu und verwirft gepufferte Bilder beim
Flush. Der [Pipeline-Test](gstreamer/tests/reference.rs) erzeugt getrennte
DTS und PTS und vergleicht zwei TS-Sequenzen mit je 25 Bildern gegen
`tsdemux`, `mpegvideoparse` und libav. Alle 50 PTS stimmten überein.
Der [Messbericht](benchmarks/README.md#videodecoder) ergänzt den Vergleich
mit 750 Bildern bei 720 × 576.

**M5d · Halbbilder und Feldprädiktion**

Der Decoder setzt I/I-, I/P-, P/P- und B/B-Paare in beiden Reihenfolgen
zusammen. Die [Vektordecodierung](src/video/decoder/vectors.rs) und die
[Bewegungskompensation](src/video/decoder/motion.rs) behandeln Feldprädiktion,
16×8 und Dual Prime nach H.262, Abschnitte 7.6.3 bis 7.6.7. Bei der Prädiktion
aus dem ersten Halbbild derselben Referenz reichen 128 Byte temporärer
Speicher für einen halben Makroblock. Die Zahl der Bildpuffer bleibt gleich.
Unvollständige Paare werden bei Verlust, Flush und Streamende verworfen.

Die [Kerntests](tests/interlaced.rs) prüfen alle Paararten, Zeilenlage
in Y, Cb und Cr, fehlerhafte Felder und Neustart. Der
[libav-Vergleich](tests/interlaced_reference.rs) umfasst 72 zeilenversetzt
aufgenommene Vollbilder sowie acht Bilder aus separat codierten Halbbildern
bei 576i/25 und 480i/29,97, jeweils mit beiden Feldreihenfolgen. Für die
getrennten Felder kombinieren wir Intra-Slices halber Bildhöhe mit eigenen
Headern und Prädiktionsdaten. Bei sechs weiteren Bildern mit 16×8 und
Dual Prime stimmte jeder sichtbare Abtastwert überein.

Die [GStreamer-Tests](gstreamer/tests/decoder.rs) prüfen einzelne und
gebündelte Halbbilder, Feldreihenfolge, Wiederholungsdauer und Zeitstempel.
Bei einem ergänzenden Pipeline-Vergleich über 174 Bilder lieferten
`mpegvideoparse` und `rsmpeg2videoparse` vor unserem Decoder bytegleiche
Ausgaben. Ein Wechsel zwischen 576i und 480i mit 72 Bildern prüfte zusätzlich
die Zeitachse bei geänderter Bildrate. Die [Messungen](benchmarks/README.md#videodecoder)
halten Durchsatz, Speicher und Abweichungen zur Referenz fest.

**M5e · MPEG-1-Kompatibilität**

Der [Parser](src/video.rs) wählt die Syntax anhand des Sequenzheaders
und des folgenden Startcodes. Die beiden Formate teilen sich Bildpuffer,
IDCT, Bewegungskompensation und Ausgabereihenfolge. Der MPEG-1-Pfad
unterstützt auch 768 Pixel breite Bilder, zeilenübergreifende Slices,
ganzzahlige Bewegungsvektoren, eigene Escape-Codes, inverse Quantisierung
und reine D-Bild-Folgen. Die [Kerntests](tests/mpeg1.rs) und
[Plugin-Tests](gstreamer/tests/mpeg1.rs) nutzen dieselben selbst erzeugten
Prüfbilder. [Zwei weitere Sequenzen](tests/mpeg1_reference.rs) mit 120
Bildern prüfen die Bildgrenzen gegen GStreamer und die Ausgabe gegen libav.

**M5f · Wiedergabe und strikte Prüfung**

Der [optionale Wiedergabemodus](README.md#reserved-mpeg-2-aspect-ratios)
erhält reservierte MPEG-2-Seitenverhältniscodes als unbekannt. Die
Standardprüfung bleibt strikt. Im [lokalen Vergleich](benchmarks/CONFORMANCE.md#lep-11-im-decodervergleich)
lieferte der Decoder 1.475 Bilder aus 43 regulären Strömen. Die 1.472
bisherigen Ausgaben blieben bytegleich. Bei LEP 11 meldet der Prüfer
weiterhin die Profilverletzung. Der GStreamer-Adapter erhält das letzte
B-Bild auch mit Nullfüllung hinter dem Sequenzende.

**M5g · Schrittweise Intra-Aktualisierung**

Beim Einstieg ohne I-Bild und nach Referenzverlust verfolgt der Decoder
für jedes MPEG-2-P-Bild, welche Samples noch von fehlenden Bilddaten
abhängen. Die [Tests](tests/refresh.rs) vergleichen die erste vollständige
Ausgabe mit einer ununterbrochenen Wiedergabe. Die [GStreamer-Tests](gstreamer/tests/decoder.rs)
prüfen den Wiedereinstieg mit und ohne Ausgabeverzögerung sowie einen
weiteren Verlust während der Aktualisierung.

**M5h · Prädiktionszähler pro Makroblock**

Der [MP@ML-Prüfer](benchmarks/examples/mpml.rs) aktiviert die optionale
[Zählung nach H.262 §7.6](src/video/decoder/counts.rs). Sie folgt der
Position im Bild, unabhängig von Bewegungsvektoren und fehlenden Samples.
Im [lokalen Vergleich](benchmarks/CONFORMANCE.md#prädiktionszähler-pro-makroblock)
lag der höchste Wert bei 131. Eigene Grenzfälle prüfen, dass ab 132 ein
Verstoß gemeldet wird und der Bildvergleich weiterläuft.

**M5i · Genauigkeit der IDCT**

Die [Tests](src/video/decoder/transform/accuracy.rs) erzeugen die Blöcke
selbst. Beim Vergleich mit einer unabhängigen Gleitkommarechnung wich
kein Ausgabewert um mehr als eine Stufe ab. Die [rechnerische Schranke](src/video/decoder/transform/bounds.rs)
gilt für beliebige 8 × 8-Blöcke mit vorzeichenbehafteten 12-Bit-Koeffizienten.
Der [Prüfbericht](benchmarks/CONFORMANCE.md#genauigkeit-der-idct) trennt
die gemessenen Ergebnisse vom noch offenen formalen Nachweis.

**M5j · Videopuffer und Eingangsrate**

Der [lokale Prüfer](benchmarks/examples/mpml/vbv.rs) berechnet nach
H.262, Anhang C, wie viele Bits vor jeder Bildentnahme im Videopuffer
liegen. Er berücksichtigt die beiden Varianten von `vbv_delay`, die
Reihenfolge der Referenzbilder, Halbbilder und wiederholte Felder.
Fehlt der vorherige Anker, vergleicht er die möglichen Anfangsintervalle.
Die [Ergebnisse](benchmarks/CONFORMANCE.md#videopuffer-und-eingangsrate)
trennen Puffergrenzen, Bitrate und Bildvergleich. Die Prüfung läuft
außerhalb des Decoders und des Plugins.

**M5k · Getrennte Prüfung von Decoder und Eingaben**

Die folgenden Listen trennen den implementierten Prüfablauf von der
noch offenen formalen Abnahme.

**Abnahme des Decoders nach ISO/IEC 13818-4, §§6.3–6.4**

- [x] [Serienlauf](benchmarks/mpml.py) mit `--check decoder` trennt Standardmodus,
  Diagnoselauf und Pixelvergleich. Alle vorgeschriebenen Fälle bleiben
  unabhängig von Eingabebefunden in der Auswertung.
- [x] M5l vergleicht die Rechenwege [pro Bild und Halbbild](benchmarks/CONFORMANCE.md#statische-prüfung-mit-kontrollierten-referenzbildern).
  Eine Gegenprobe mit getrennten Referenzbildern misst die Fehlerfortpflanzung.
- [x] M5m prüft die [dynamische Ausgabe](benchmarks/CONFORMANCE.md#dynamische-prüfung-der-bildausgabe)
  an eigenen Strömen mit kontrolliertem Datenzufluss und einer synchronisierten
  Senke. Der lokale Serienlauf prüft Zeitstempel, Bilddauer, Halbbildfolge
  und Wiederholungen an allen 1.475 ausgegebenen Bildern.
- [ ] Zuordnung der Testvarianten und die Verfahren und Toleranzen je Fall
  bestätigen. Den lokalen Vergleich mit einem unabhängigen Referenzdecoder
  wiederholen und die Zwischenwerte von Teracom VLC4 einordnen.
  IDCT-Tests mit ISO/IEC 23002-1, Anhänge A und B, abgleichen.
- [ ] Für §6.4.5 die vorgeschriebenen Zufuhrraten, Messpunkte und
  Toleranzen je Fall bestätigen. Die einzelnen Anzeigezeitpunkte von
  Feldern und Wiederholungen am geforderten Ausgang nachweisen.

**Bewertung der Eingabeströme nach ISO/IEC 13818-4, §§6.1–6.2**

- [x] `--check input` prüft ausgewählte Profilgrenzen, Prädiktionszähler,
  Makroblocklängen und VBV ohne externe Bildreferenz. Verstöße und
  unbestimmte Befunde bleiben nebeneinander sichtbar.
- [ ] Vollständige Syntax-, Semantik- und Encoderbeschränkungen je Strom
  abgleichen. Die [Pufferbefunde](benchmarks/CONFORMANCE.md#nachprüfung-der-beiden-pufferverletzungen)
  für MCP10 CCETT und NTR Skipped V3, die sieben mehrdeutigen
  Anfangsintervalle und die Quantisierung der Zeitwerte anhand der
  anwendbaren Testvorgaben bewerten.

### M5n · Stabilität der Wiedergabe

Ziel ist eine belastbare Aussage zur heutigen Kette
`rsmpeg2tsdemux ! rsmpeg2videoparse ! rsmpeg2videodec`. Der
[Prüfaufbau und die Messwerte](benchmarks/README.md#sd-wiedergabe-unter-last)
trennen Durchsatz, Medienzeit und tatsächlich verstrichene Zeit.

- [x] [Live-Quelle und Aufnahme](gstreamer/tests/reference.rs) mit
  denselben codierten Bytes über alle drei eigenen Elemente vergleichen.
  Bildfolge, PTS und sichtbare Pixel zusätzlich gegen libav prüfen.
- [x] [Paketverlust und beschädigte Eingaben](gstreamer/tests/streams/recovery.rs)
  vom TS-Paket bis zum Rohbild verfolgen. Wiederanlauf am nächsten
  unabhängigen Bild und Neustart nach Flush ohne alte Bilder prüfen.
- [x] [Rückstau](gstreamer/tests/endurance.rs) auf beiden Zweigen einzeln
  erzeugen. Nach Freigabe müssen alle Bilder und PES-Marker in der richtigen
  Reihenfolge eintreffen, auch über den 33-Bit-Zeitüberlauf hinweg.
- [x] Drei Stunden Medienzeit bei 720 × 576 und 25 Hz beschleunigt
  durchlaufen. Alle Zeitstempel gegen zwei unabhängige Sollfolgen prüfen.
  Nach dem Warmlauf darf der gemessene Prozessspeicher um höchstens
  16 MiB steigen. Das ist eine lokale Prüfschwelle.
- [x] Zwei Stunden mit Systemuhr und Markern sowie zwei Stunden mit
  einer lokal installierten Sprachaufnahme und externem MP2-Decoder
  prüfen. Im [Audiolauf](benchmarks/README.md#zeitversatz-mit-decodierter-audiospur)
  hielten alle 60.000 Übergabepaare die lokale Grenze von 40 ms ein.
  Die Differenz der mittleren Abweichung zwischen erster und letzter
  Minute betrug −0,552 µs. Der Nachweis endet an den GStreamer-Senken.

### M5o · CI und Vorbereitung von mpeg2 0.2.0

- [x] [CI](.github/workflows/ci.yml) mit eigenen Testströmen einrichten.
  Sie prüft Formatierung, Clippy, Dokumentation, den Kern mit und ohne
  `alloc`, vier Cross-Build-Ziele und GStreamer mit libav-Vergleichen.
  ISO-Material, Echtzeitprüfungen und Dauerläufe bleiben lokal.
- [x] API mit dem veröffentlichten Paket 0.1.0 vergleichen. Die
  [Migrationshinweise](CHANGELOG.md) erklären das zusätzliche Feld
  `AccessUnit::mpeg1` und die neuen Fehler `MissingReference` und
  `NeedSecondField`. Tests prüfen die 16-MiB-Grenze, den Wiederanlauf
  und den Wechsel zur sofortigen Bildausgabe.
- [x] Das [Wiedergabebeispiel](examples/decode.rs) und das separat
  installierte Plugin mit demselben selbst erzeugten Transportstrom
  vergleichen. Bei 50 Bildern mit 352 × 288 Pixeln stimmten alle
  7.603.200 I420-Bytes überein. Die größte Abweichung zu libav betrug
  zwei Stufen pro Sample.
- [x] Lizenzen des Workspace und Inhalt des Kernpakets prüfen, das
  entpackte Crate mit beiden Feature-Konfigurationen testen und den
  [Veröffentlichungsablauf](README.md#ci-and-release-checks) ohne Upload
  ausführen. Die [Plugin-Installation](README.md#gstreamer-plugin) bleibt
  unabhängig von crates.io.
- [x] Den [ersten GitHub-Lauf](https://github.com/Streetblock/mpeg2-rs/actions/runs/51698262277)
  auswerten. Der Wechsel der Chroma-Position zwischen MPEG-1 und MPEG-2
  wird unter GStreamer 1.24 und 1.28 geprüft. Beide Umgebungen vergleichen
  offene und geschlossene Bildgruppen mit libav.
  Eine Veröffentlichung erfordert einen gesonderten Auftrag.

### M6 · Encoder

Der [interne Bitwriter](src/video/encoder.rs) schreibt bereits Bits,
Startcodes, Sequenz-, Bild- und Slice-Header in einen vom Aufrufer
bereitgestellten Puffer. Er braucht weder Heap noch `std`. Der [Referenztest](tests/interlaced_reference.rs) und die
[Profil- und Levelprüfung](tests/mpml.rs) verwenden ihn bereits.
Der Referenztest prüft
feste Sollbytes, Ausrichtung, Platzmangel und die unabhängige Decodierung
durch libav. Die vorgegebenen Makroblöcke und VLCs bleiben Testdaten.

1. **M6a · I-Bilder.** Progressives I420 in den Encoder einspeisen.
   Den Bitwriter einbinden. Vorwärts-DCT,
   Quantisierung und Entropiecodierung für I-Bilder implementieren.
   Einen einfachen Elementarstrom über
   [`GstVideoEncoder`](https://gstreamer.freedesktop.org/documentation/video/gstvideoencoder.html)
   ausgeben und durch einen unabhängigen Decoder abspielen.
2. **M6b · P-Bilder.** Begrenzte Bewegungssuche und Vorwärtsprädiktion
   ergänzen. Referenzbilder mit denselben Routinen wie im Decoder lokal
   rekonstruieren und auf Fehlerfortpflanzung prüfen.
3. **M6c · B-Bilder.** Bidirektionale Prädiktion und konfigurierbare
   GOPs ergänzen. PTS, DTS, Latenz und erzwungene Schlüsselbilder prüfen.
4. **M6d · Sendebetrieb.** Zeilensprung, Szenenwechsel, variable und konstante
   Zielbitrate sowie das VBV-Puffermodell ergänzen. Einen Modus mit geringer
   Verzögerung ohne B-Bilder anbieten.

**Abnahme für M6**

Die Ausgabe durch einen unabhängigen Bitstromprüfer und einen
externen Decoder schicken. Bildzahl, Bildfolge, Profil- und Levelgrenzen,
Pufferfüllstand und Bitrate über die Zeit prüfen. Für ruhige, bewegte und
verrauschte Szenen bei gleicher Bitrate Qualität (PSNR/SSIM), Laufzeit und
Speicher mit einem Referenzencoder vergleichen. Eigene Rücklesetests allein
können gemeinsame Fehler von Encoder und Decoder verdecken.

### M7 · TS-Muxer

Zunächst mit unabhängig codierten Testspuren prüfen.
PES bilden, PIDs vergeben, PAT und PMT wiederholen, PCR einfügen und
Kontinuitätszähler führen. Erst einen Einzelprogrammstrom mit 188-Byte-Paketen
erzeugen, dann Audio, mehrere Programme, konstante Transportrate mit
Nullpaketen und M2TS ergänzen. Für mehrere Eingänge im Plugin
[`GstAggregator`](https://gstreamer.freedesktop.org/documentation/base/gstaggregator.html)
einsetzen.

**Abnahme für M7**

Ein externer Demuxer liefert beide eingespeisten Spuren
bytegenau zurück. PCR-Abstände, Zeitstempel, Tabellenintervalle und
Transportpuffer mit einem unabhängigen Analysator prüfen. Ein früher
endender Audioeingang darf die Videoausgabe nicht blockieren.

### M8 · Freigabe für Aufnahme und Wiedergabe

- [ ] **Wiedergabe** mit eigenem Demuxer, Parser und Decoder. Die
  M5n-Prüfungen mit Aufnahmen aus M6 und M7 wiederholen. Programmwechsel,
  Suchen, Streamabbruch und Neustart über die gesamte Kette testen.
- [ ] **Aufnahme** mit eigenem Encoder und Muxer. Das Ergebnis in einer
  fremden Pipeline abspielen. Umgekehrt fremde Aufnahmen lesen.
- [ ] **Vollständiger Durchlauf** von Rohvideo über Encoder, TS-Muxer,
  TS-Demuxer, Parser und Decoder zurück zum Rohvideo. Audio synchron
  durchreichen. Einen mehrstündigen Lauf auf wachsenden Speicherbedarf,
  Zeitdrift und blockierte Ausgänge untersuchen.
- [ ] **Freigabebericht** mit unterstützten Profilen, Leveln, Plattformen,
  Testmaterial, Messergebnissen und offenen Abweichungen erstellen. API,
  Beispiele, Paketinhalt, Lizenzhinweise und Installationsweg des Plugins prüfen.

## Ausbau nach Priorität

Die Abdeckung ab M1 in einer Matrix für **Lesen, Decodieren, Encodieren
und GStreamer** getrennt führen. Jeder Eintrag erhält einen Testfall,
einen Status und bekannte Einschränkungen. Nur zulässige Kombinationen aus
Profil und Level aufnehmen. Bei fehlender Unterstützung einen verständlichen
Fehler liefern.

1. **HD und professionelle Formate.** Simple Profile separat prüfen und
   Main Profile auf 720p und 1080i erweitern. Dann 4:2:2, High
   Profile und zulässige HighP-Kombinationen für 1080p50/60 prüfen.
2. **Weitere System- und Containerformate.** Program Stream mit Pack- und
   Systemheadern, Zeitbasis und Suchindex ergänzen. Den MP4-Pfad zunächst
   über bestehende Containerwerkzeuge testen. [MP4](https://www.iso.org/standard/79110.html)
   und fragmentiertes MP4 getrennt behandeln. Beim Umverpacken müssen
   codierte Bilddaten, Darstellungszeiten und Bildreihenfolge erhalten bleiben.
3. **Spezialprofile.** SNR Scalable, Spatially Scalable und Multiview
   jeweils mit geeigneten Mehrschicht-Testströmen entwickeln. Abhängigkeiten
   zwischen Schichten und die Wiedergabe der Basisschicht prüfen.
4. **Breitere TS-Unterstützung.** Je nach Einsatz DVB-/ATSC-Tabellen,
   Untertitel, Metadaten und zusätzliche Audioformate ergänzen.
   Fehlerkorrektur für 204-Byte-Pakete separat bewerten.

## Prüfungen ab der ersten Änderung

| Bereich | Laufende Prüfung |
| --- | --- |
| Sicherheit | Eingabelängen, Bildgrößen und Speicherbedarf vor jeder Allokation prüfen. Grenzen für Spuren, Puffer und Arbeit pro Eingabe setzen. Parser und Zustandswechsel mit Fuzzing testen. Minimalfälle als Regressionstests behalten. |
| Portabilität | [Kern ohne Heap](README.md#architecture) auf Bare Metal bauen. `alloc` für Bildpuffer zulassen. Linux nativ testen, FreeBSD, Windows und macOS zunächst cross-kompilieren und vor Supportzusagen nativ testen. |
| GStreamer | Mit [GstHarness](https://gstreamer.freedesktop.org/documentation/check/gstharness.html) Daten, Caps, Segmente, Flush und EOS je Element prüfen. Zusätzlich vollständige Pipelines mit langsamen Abnehmern, Rückstau und Formatwechseln ausführen. |
| Leistung | Ab M1 Durchsatz, Speichermaximum und Kopien messen. Ab M5 Bilder/s, Latenz, CPU und Qualität auf festgehaltener Hardware ergänzen. Erst die skalare Variante absichern, dann SIMD und Parallelisierung gegen dieselben Testfälle prüfen. |
| Rechte | Testdaten mit Herkunft und Nutzungsrechten erfassen. Fremdcode und Werkzeuge getrennt halten. Vor Veröffentlichung Abhängigkeiten, MIT-/Apache-2.0-Hinweise, Namen und relevante Patente nach Funktion und Zielmarkt prüfen. |

Für die erste Freigabe auf einem dokumentierten Linux-Referenzsystem
mindestens Echtzeit für 720 × 576 bei 25 Bildern/s anstreben. Encoder und
Decoder einzeln sowie die gesamte Pipeline messen. Den Messaufbau und die
Grenzen für Latenz, Qualität und Speicher vor dem jeweiligen Optimierungslauf
festlegen. Ein reiner PID-Benchmark erlaubt keine Aussage zur Videoleistung.

## Referenzlauf

Im Projektstamm mit Rust und GStreamer ausführbar. Der Lauf erzeugt
einen kurzen Teststrom und liest dessen Paketkennungen mit dem aktuellen
Rust-Beispiel. Die Videocodierung und -decodierung übernehmen hier vollständig
die vorhandenen GStreamer-Elemente. Die Dateien bleiben im ausgegebenen
temporären Verzeichnis.

```sh
set -eu
work=$(mktemp -d)
echo "$work"
gst-launch-1.0 -q videotestsrc num-buffers=25 pattern=ball ! \
  video/x-raw,format=I420,width=352,height=288,framerate=25/1 ! \
  mpeg2enc format=3 b-per-refframe=2 ! mpegvideoparse ! \
  mpegtsmux ! filesink location="$work/clip.ts"
cargo run --locked --quiet --example pids < "$work/clip.ts"
cargo build --locked -p gst-plugin-mpeg2rs
export GST_PLUGIN_PATH_1_0="$PWD/target/debug${GST_PLUGIN_PATH_1_0:+:$GST_PLUGIN_PATH_1_0}"
gst-inspect-1.0 rsmpeg2tsdemux
gst-inspect-1.0 rsmpeg2videoparse
gst-launch-1.0 -q filesrc location="$work/clip.ts" ! tsdemux ! \
  mpegvideoparse ! avdec_mpeg2video ! video/x-raw,format=I420 ! \
  filesink location="$work/ref.yuv"
test "$(wc -c < "$work/ref.yuv")" -eq 3801600
gst-launch-1.0 -q filesrc location="$work/clip.ts" ! rsmpeg2tsdemux ! \
  mpegvideoparse ! avdec_mpeg2video ! video/x-raw,format=I420 ! \
  filesink location="$work/demux.yuv"
cmp "$work/ref.yuv" "$work/demux.yuv"
gst-launch-1.0 -q filesrc location="$work/clip.ts" ! rsmpeg2tsdemux ! \
  rsmpeg2videoparse ! avdec_mpeg2video ! video/x-raw,format=I420 ! \
  filesink location="$work/rust.yuv"
cmp "$work/demux.yuv" "$work/rust.yuv"
```

Der lokale Referenzlauf mit GStreamer 1.28.2 lieferte 25 Bilder
(2 I-, 8 P- und 15 B-Bilder). Die Größenprüfung erwartet 25 × 352 × 288 × 3/2
Bytes für I420. `cmp` prüft die Pixel und die Reihenfolge. Der automatisierte
Pipeline-Test prüft zusätzlich die Präsentationszeit jedes Bildes. Auch bei
späteren Vergleichen nur ein Element pro Test austauschen.

## Normen und Vergleich

- [ITU-T H.222.0 / ISO/IEC 13818-1](https://www.itu.int/rec/T-REC-H.222.0/en)
  für Transport- und Programmströme, insbesondere Abschnitt 2.4 für TS und PES.
- [ITU-T H.262 / ISO/IEC 13818-2](https://www.itu.int/rec/T-REC-H.262/en)
  für Videosyntax, Rekonstruktion sowie Profile und Level in den Kapiteln 6–8.
- [ISO/IEC 13818-4](https://www.iso.org/standard/40092.html) mit den
  einschlägigen Ergänzungen für getrennte Prüfungen von Bitströmen und
  Decodern. Passende Konformitätsvektoren früh beschaffen. Fehlende Tests
  als offen ausweisen. Interoperabilität mit einer Referenz allein belegt
  keine Normkonformität.
