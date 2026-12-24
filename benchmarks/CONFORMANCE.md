# MPEG-2 Video im Main Profile @ Main Level

**Stand 24. Dezember 2026, M5j. Die Abnahme ist offen.**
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
überein. Unter M5e verwendeten beide Referenzläufe dieselben 48 entpackten
Ströme, geprüft über SHA-256. Für M5f haben wir die 43 regulären Ströme
erneut mit M5e und libav verglichen. Der Vergleich umfasst die Präsentationsreihenfolge und
alle sichtbaren Samples der drei Ebenen. Ein fehlendes Halbbild, eine
abweichende Ausgabelänge oder übersprungene Bilder führen zum Fehler.

| Eingaben | Vollständig decodiert | Ausgabebilder | Innerhalb der eigenen Grenzen gegen MSSG | Gegen libav |
| --- | ---: | ---: | ---: | ---: |
| M5e regulär | 42 von 43 | 1.472 | 42 von 42 | 38 von 41 |
| M5f regulär, Wiedergabeoption | 43 von 43 | 1.475 | 43 von 43¹ | 39 von 42 |
| M5e zusätzliche Grenzfälle | 5 von 5 | 176 | 4 von 4 | 3 von 4 |

¹ Der MSSG-Vergleich für M5f stützt sich auf die vorherigen Messungen.
Wir haben die neuen I420-Ausgaben für 42 Ströme bytegenau gegen M5e
und für LEP 11 gegen den damaligen Wiedergabeversuch geprüft. Wir haben
MSSG für M5f nicht erneut ausgeführt. Die Tabelle zählt Pixelvergleiche.
Bei LEP 11 bleibt der Profilverstoß bestehen.

Im erneuten Vergleich M5f gegen M5g blieben bei allen 43 regulären
Strömen die 1.475 I420-Ausgaben in Anzeigereihenfolge bytegleich. Die
Wiedergabeoption war in beiden Läufen aktiv. Nur LEP 11 meldete weiterhin
eine Profilverletzung. Die fünf zusätzlichen Grenzfälle sind in diesem
Vergleich nicht enthalten.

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

Für die MPEG-1-Fälle verwendet der Parser eine eigene Tabelle für das
Seitenverhältnis. Bei wiederholten MPEG-1-Sequenz- und Gruppenheadern vor einem
P-Bild toleriert der Decoder die Fortsetzung nur mit kompatiblem,
unbeschädigtem Anker und intakter Verbindung. Bei zufälligem Einstieg,
Referenzverlust und `broken_link` scheitert die Prädiktion wie vorgesehen.

## LEP 11 im Decodervergleich

M5e (`65a0d1e`) und die Standardeinstellung von M5f verwerfen schon den
ersten Sequenzheader. Der Strom signalisiert
MPEG-2 MP@ML und `aspect_ratio_information = 8`.
[H.262, Tabelle 6-3](https://www.itu.int/rec/dologin_pub.asp?id=T-REC-H.262-201202-T%21Amd4%21PDF-E&lang=e&type=items#page=54)
reserviert 5 bis 15 und verbietet 0. Für Main Profile lässt
[Tabelle 8-5](https://www.itu.int/rec/dologin_pub.asp?id=T-REC-H.262-201202-T%21Amd4%21PDF-E&lang=e&type=items#page=133)
nur 1 bis 3 zu. Aus diesen Tabellen ergibt sich kein Ersatzwert für 8.
Welches Verhalten der Testautor erwartete, bleibt offen.

Alle folgenden Decoder lieferten drei Bilder mit 720 × 576 Samples in der
Reihenfolge I, B, P. Die Fehler beziehen sich auf die sichtbaren I420-Werte
des MSSG-Decoders mit Referenz-IDCT. Die Metadaten stammen jeweils aus der
genannten Schnittstelle. PAR bezeichnet hier Pixelbreite geteilt durch Pixelhöhe.

| Decoder oder Versuch | Seitenverhältnis | Max. Fehler | Größte MAE je Bildebene |
| --- | --- | ---: | ---: |
| MSSG | Rohe Ausgabe ohne PAR | 0 | 0 |
| FFmpeg 8.0.1 | ffprobe meldet SAR und DAR als unbekannt | 2 | 0,02239583 |
| libmpeg2 0.5.1 | mpeg2dec meldet undefinierte Pixelmaße (0 × 0) | 2 | 0,02673129 |
| Filmcraft 0.9.0 | SequenceInfo meldet PAR 1/1, keine DAR | 1 | 0,00007716 |
| OxideAV 0.0.15 | Der Sequenzheader behält den Code als `Reserved` | 2 | 0,00457899 |
| mpeg2-rs, Wiedergabeoption | Rohwert 8, `pixel_aspect_ratio() == None` | 1 | 0,00008681 |

Mit [`allow_reserved_aspect_ratio()`](../README.md#reserved-mpeg-2-aspect-ratios)
akzeptiert die MPEG-2-Sequenzprüfung zusätzlich die Werte 5 bis 15.
Eingabedatei, Pixelrekonstruktion und Profilgrenzen bleiben unverändert.
Von 1.866.240 Samples wichen im Vergleich zu MSSG 57 um eine Stufe ab.
Nur LEP 11 löste im regulären Satz eine Profilwarnung aus, bei allen drei
Bildern. Die drei Bilder lagen auch gegen libav innerhalb der lokalen Grenzen.

### GStreamer und eigene Kontrollfälle

Bei GStreamer 1.28.2 signalisiert bereits `mpegvideoparse` die PAR 10000/9157.
Das entspricht dem [MPEG-1-Wert für Code 8](../tests/video_syntax.rs).
Sowohl `avdec_mpeg2video` als auch `mpeg2dec` reichen diesen Wert weiter.
Die Pixel stimmen jeweils bytegenau mit dem direkt aufgerufenen Decoder
überein. Mit der Wiedergabeoption lässt der Rust-Parser die PAR in den
komprimierten Caps offen. Bei reserviertem Code setzt der Rust-Decoder
am Rohvideoausgang 1/1, auch hinter `mpegvideoparse`. Dieser Ersatzwert
ist eine Entscheidung für die Ausgabe und keine Angabe des Stroms.

Im selbst erzeugten Kontrollstrom (`videotestsrc pattern=ball`, drei
I420-Bilder mit 720 × 576 bei 25 Hz, `avenc_mpeg2video max-bframes=1`)
haben wir alle 16 Seitenverhältniscodes einzeln geprüft. Für 5 bis 15
lieferten FFmpeg, libmpeg2 über GStreamer, Filmcraft, OxideAV und der
Rust-Versuch jeweils dieselben Pixel wie bei ihrem eigenen Lauf mit Code 1.
Der Rust-Versuch und OxideAV lehnten 0 weiterhin ab.

Ein **separater Fehler** betraf die Kombination `mpegvideoparse ! rsmpeg2videodec`.
Bei LEP 11 bleibt ein Nullbyte hinter dem Sequenzende im letzten Puffer.
Der [Decoderkern](../src/video/decoder.rs) lehnt den Rest ab. In M5e
fehlte so auch bei einem eigenen Strom mit gültigem Code 2 das letzte
B-Bild. Unser Parser trennt Füllbytes ab. Seit M5f ignoriert der
[GStreamer-Adapter](../gstreamer/src/decoder.rs) reine Nullfüllung direkt
hinter einem vollständigen Sequenzende. Beide Parserpfade lieferten alle
drei Bilder bytegleich zum Rust-Kern. Die [Regressionstests](../gstreamer/tests/decoder.rs)
prüfen 0, 1, 3 und 128 Füllbytes sowie Bildreihenfolge und Zeitstempel.
Fremde Restdaten und ein unvollständiges Startcode-Präfix im selben
Puffer bleiben Fehler.

## Schrittweise Intra-Aktualisierung

Nach [H.262 §6.1.1.6](https://www.itu.int/rec/dologin_pub.asp?id=T-REC-H.262-201202-T%21Amd4%21PDF-E&lang=e&type=items#page=24)
kann beim Einstieg auf einen Sequenzheader ein P-Bild folgen. Die Zeit
bis zur vollständigen Rekonstruktion hängt von der Codierung ab.
[Anhang D.13.3.2](https://www.itu.int/rec/dologin_pub.asp?id=T-REC-H.262-201202-T%21Amd4%21PDF-E&lang=e&type=items#page=183)
beschreibt, wie Bewegung fehlende Bildinformation weitertragen kann.

Bei unserem [32 × 16-Teststrom](../tests/pictures/refresh.rs) ersetzen
zwei P-Bilder nacheinander die linke und rechte Bildhälfte. M5f meldete
beim Einstieg ohne I-Bild zweimal `MissingReference`. M5g hält das erste
Bild zurück und rekonstruiert das zweite vollständig. Nach einem
Referenzverlust stimmten das wiederhergestellte Bild und das folgende
Kopierbild bytegenau mit libav bei intaktem I-Vorlauf überein. Im
[GStreamer-Test](../gstreamer/tests/decoder.rs) blieb der Zeitstempel des
ersten vollständigen Bildes bei 80 ms. Bei einer erneuten Lücke beginnt
die Aktualisierung von vorn.

Die [Bewegungstests](../tests/prediction.rs) prüfen Halbpixelbewegung in
beide Richtungen, übersprungene Makroblöcke und Restwerte. Die
[Halbbildtests](../tests/interlaced.rs) prüfen beide Feldreihenfolgen,
einzelne und gebündelte Halbbilder sowie 16×8-Prädiktion. Ein unabhängiger
Vergleich der [Bitmasken](../src/video/decoder/refresh.rs) mit einer
Berechnung pro Sample prüft auch Farbdifferenzwerte. Die
[Mutationstests](../tests/refresh.rs) verglichen bei 250.000 veränderten
Folgen jedes ausgegebene Bild mit einer Decodierung ohne Referenzverlust.

## Prädiktionszähler pro Makroblock

[H.262 §7.6](https://www.itu.int/rec/dologin_pub.asp?id=T-REC-H.262-201202-T%21Amd4%21PDF-E&lang=e&type=items#page=92)
begrenzt den Prädiktionszähler jedes Makroblocks im P-Bild auf höchstens
131. Die [optionale Prüfung](../src/video/decoder/counts.rs) setzt ihn bei
Intra auf null. Ein übersprungener Makroblock übernimmt den bisherigen
Wert, jede andere Inter-Codierung erhöht ihn um eins. Das gilt auch bei
Nullbewegung. B-Bilder und MPEG-1 gehen nicht in die Zählung ein.

Die Position bezieht sich auf das zuletzt rekonstruierte Referenzbild
in Decodierreihenfolge. Beim Wechsel zum Halbbild verwenden wir das Maximum
der beiden zugehörigen Vollbildzeilen im Makroblockraster. Beim Wechsel
zum Vollbild zählt das Maximum beider Halbbilder an dieser Position.
Zwischen Halbbildern zählt das zuletzt decodierte Feld unabhängig von
der tatsächlichen Referenzwahl. Das Raster schließt die Randauffüllung ein.

Bei unbekannter Vorgeschichte führt der Prüfer eine Untergrenze. Ab 132
ist der Verstoß sicher und der Zähler bleibt bis zum Intra-Reset bei 132.
Darunter wird ein unklarer Befund separat ausgewiesen. Ob alle Pixel
rekonstruierbar sind, ermittelt weiterhin die Intra-Aktualisierung aus M5g.

Im lokalen Lauf über die **43 regulären Ströme** enthielten 36 Ströme
MPEG-2-P-Bilder. Bei 771.163 geprüften Makroblöcken lag das Maximum bei
131. Es gab weder Verstöße noch unbestimmte Fälle. Alle 1.475 sichtbaren
I420-Bilder in Anzeigereihenfolge waren bytegleich zu M5g (`2001aea`).
Die Wiedergabeoption für reservierte Seitenverhältnisse war in beiden
Läufen aktiv. Nur LEP 11 meldete eine Profilverletzung. Die fünf
zusätzlichen Grenzfälle und der MSSG-Vergleich wurden nicht wiederholt.

Die [eigenen P-Bilder](../tests/prediction.rs) prüfen die Grenze 131/132,
Skip, Restwerte und Sättigung. Die [Halbbildtests](../tests/interlaced.rs)
prüfen beide Feldfolgen und den Wechsel der Bildstruktur. Im
[Prüfprogramm](examples/mpml.rs) überschreitet gezielt nur der rechte
Makroblock eines 32 × 16-Bildes die Grenze. Der Vergleich verarbeitet
alle 134 Bilder und erkennt auch die absichtlich abweichende Referenzausgabe.

## Genauigkeit der IDCT

[H.262 (2012), Anhang A](https://www.itu.int/rec/dologin_pub.asp?id=T-REC-H.262-201202-T%21Amd4%21PDF-E&lang=e&type=items#page=143)
verlangt die Genauigkeit nach [ISO/IEC 23002-1:2006](https://www.iso.org/standard/42030.html)
einschließlich der Anhänge A und B. [Korrigendum 2 von 2006](https://www.itu.int/rec/dologin_pub.asp?id=T-REC-H.262-200605-S%21Cor2%21PDF-E&lang=e&type=items#page=7)
ersetzte den Verweis auf die zurückgezogene IEEE 1180. Die Tests laufen
mit selbst erzeugten Daten und ohne externe Referenzsoftware.

### Vergleich mit der mathematischen Referenz

Die [Testreferenz](../src/video/decoder/transform/accuracy.rs) berechnet
Vorwärts- und Rücktransformation durch zwei Matrixprodukte mit `f64`.
Für jeden Wertebereich startet der Generator nach §5.5.1.2 mit dem
Zustand 1. Der zweite Durchgang kehrt die Vorzeichen der Eingabewerte
vor der Vorwärtstransformation um. Nach der Rundung werden die
Koeffizienten auf −2.048 bis 2.047 begrenzt. Die Rücktransformation
rundet halbe Werte von null weg. Wir prüfen den Fehler bereits vor
der Begrenzung auf −256 bis 255. Die Statistik nach §5.5.1.3 verwendet
die begrenzten Werte.

In M5h lief der Generator über alle drei Bereiche weiter. Auch die
Rundung der vier in §5.2 genannten Frequenzpositionen war unvollständig.
Ein zusätzlicher lokaler Vergleich mit direkter zweidimensionaler
Summation in `long double` zeigte bei weiteren Frequenzen Rundungsunterschiede
an exakt halben Werten. Die Testreferenz fasst in solchen Grenzfällen
die Kosinusterme mit ganzzahligen Gewichten zusammen. Wenn sich alle
irrationalen Terme aufheben, lässt sich der Wert als Vielfaches von
1/8 exakt runden. Im erneuten Vergleich stimmten für 80.000 Blöcke
die erzeugten Eingaben, die gerundeten DCT-Koeffizienten und die
IDCT-Referenzwerte jeweils an allen 5.120.000 Positionen überein.

Die drei Grundbereiche sind −256 bis 255, −5 bis 5 und −300 bis 300.
Der zusätzliche Bereich umfasst −384 bis 383. Die Auswahl der langen
Reihen folgt [Hinds et al., Abschnitt 2.1](https://doi.org/10.1117/12.740220).
Für jede Reihe und jedes Vorzeichen gelten separat die strengeren Grenzen
des Kurztests. Die Tabelle zeigt das jeweilige Maximum über alle acht
Reihen, einschließlich des vierten Bereichs.

| Prüfgröße | Grenze im Kurztest | 10.000 Blöcke je Reihe | 1.000.000 Blöcke je Reihe |
| --- | ---: | ---: | ---: |
| Größte absolute Abweichung | 1 | 1 | 1 |
| Betrag des mittleren Fehlers je Position | 0,015 | 0,0002 | 0,00001 |
| Mittlerer quadratischer Fehler je Position | 0,06 | 0,0002 | 0,000023 |
| Betrag des mittleren Fehlers insgesamt | 0,0015 | 0,0000046875 | 0,0000006094 |
| Mittlerer quadratischer Fehler insgesamt | 0,02 | 0,0000171875 | 0,0000125781 |

Der Nullblock ergibt exakt null. Bei allen 4.096 DC-Blöcken mit
Mismatch-Korrektur aus [H.262 (2000), Anhang A, Punkt 4](https://www.itu.int/rec/dologin_pub.asp?id=T-REC-H.262-200002-S%21%21PDF-E&lang=e&type=items#page=133)
stimmen sämtliche Ergebnisse bereits vor der Begrenzung exakt überein.
Weitere 2.046 Blöcke mit horizontaler oder vertikaler Frequenz 4 prüfen
gezielt die Sättigung der Intra-Ausgabe und der vorzeichenbehafteten
Differenzen.

### Fehlergrenze für den Festkommakern

Der [Intervalltest](../src/video/decoder/transform/bounds.rs) prüft
alle 64 eindimensionalen Gewichte anhand ganzzahliger Quadratwurzeln.
Die Abweichung beträgt je Gewicht höchstens 2⁻²⁴. Beide Faktoren eines
zweidimensionalen Gewichts haben einen Betrag von höchstens 1/2.
Daher ist der Fehler ihres Produkts ebenfalls höchstens 2⁻²⁴.
Der Kern rundet erst nach beiden Durchgängen. Pro Ausgangswert ist
der Fehler vor dem Runden höchstens 64 × 2.048 × 2⁻²⁴ = 1/128.
Nach dem Runden können die ganzzahligen Werte höchstens eine Stufe
auseinanderliegen. Begrenzen auf dasselbe Intervall vergrößert den Fehler
nicht. Die Mittelwerte werden zusätzlich statistisch geprüft.

**Offen bleibt der formale Abgleich** der DC-Fälle und der langen
Prüfreihen mit dem vollständigen Wortlaut der Anhänge A und B von
ISO/IEC 23002-1. M5i ändert ausschließlich Tests und Dokumentation.

## Videopuffer und Eingangsrate

M5j prüft den **Eingabestrom**. Die [VBV-Simulation](examples/mpml/vbv.rs)
berechnet den Füllstand des hypothetischen Videopuffers nach
[H.262, Anhang C](https://www.itu.int/rec/dologin_pub.asp?id=T-REC-H.262-201202-T%21Amd4%21PDF-E&lang=e&type=items#page=161).
Sie läuft im lokalen Prüfprogramm. Der Decoder und das GStreamer-Plugin
bleiben unverändert. Die Zeit für die Decodierung auf der CPU geht
in diese Rechnung nicht ein.

### Lokaler Vergleich mit M5i

Alle 43 regulären Archive bestanden die Prüfsummenkontrolle. Die
1.475 I420-Bilder blieben in Anzeigereihenfolge bytegleich. Dazu haben
wir M5i (`98844c6`) und M5j mit denselben lokalen Ausgaben aus M5h
verglichen, mit den Grenzen 0 für Einzelfehler und Ebenen-MAE. Die
sechs MPEG-1-Ströme mit 287 codierten Einheiten fallen außerhalb der
VBV-Prüfung nach H.262. Die übrigen 37 Ströme enthalten 1.378 codierte
Einheiten einschließlich einzeln codierter Halbbilder. MSSG und die
fünf zusätzlichen Grenzfälle wurden für M5j nicht erneut ausgeführt.

| Prüfung | Ohne Befund | Grenzwert verletzt | Anfangszeit entscheidend |
| --- | ---: | ---: | ---: |
| Pufferbelegung bei den signalisierten Zeiten | 28 | 2 | 7 |
| Eingangsrate zwischen Bildstartcodes | 3 | 28 | 3 |
| Beide Bedingungen im selben Zeitablauf | 6 | 30 | 1 |

Die Ratenzeile umfasst 34 Ströme. Zwei weitere verwenden durchgehend
`vbv_delay = 0xffff`. Der verbleibende Strom enthält nur ein Bild
und damit kein Paar von Bildstartcodes. Der Prüfer testet dort
trotzdem, ob die restlichen Bits
rechtzeitig eintreffen können. Die letzte Tabellenzeile zählt eine
Sequenz nur dann als bestanden, wenn alle zulässigen Anfangszeiten
beide Bedingungen erfüllen. Scheitert jede Variante, können die
Ursachen je nach Anfangszeit verschieden sein.

### Nachprüfung der beiden Pufferverletzungen

Ein zweiter lokaler Parser las die Startcodes und die für die Zeitrechnung
benötigten Headerfelder unabhängig vom Rust-Code. Die Ergebnisse stimmten
bei allen 1.378 codierten MPEG-2-Bildeinheiten (AU) überein. Bei beiden
auffälligen Strömen lieferte auch GStreamers `mpegvideoparse` 1.28.2
dieselben Bytes und Bildgrenzen. Eine separate Bruchrechnung bestätigte
die Detailausgabe für 2.493 Intervalle und 12 Grenzverletzungen über
alle untersuchten Anfangszeiten hinweg. Die AU-Nummerierung beginnt bei 0.

| Strom | AU | Erstes Intervall | Befund vor der Entnahme | Zeitabstand zur Grenze |
| --- | ---: | --- | ---: | ---: |
| MCP10 CCETT | 0 | 2 Halbbildperioden | 322,95 Bit fehlen | 7,279 Takte zu spät |
| MCP10 CCETT | 0 | 3 Halbbildperioden | 53.937,84 Bit fehlen | 1.806,928 Takte zu spät |
| MCP10 CCETT | 1 | beide Varianten | 323,56 Bit fehlen | 7,280 Takte zu spät |
| NTR Skipped V3 | 0 | `low_delay` | 19.922,79 Bit über der Kapazität | 119,536 Takte zu früh |

Der Zeitabstand ergibt sich aus der Ankunft des letzten benötigten Bits
bei einem Unterlauf bzw. dem Erreichen der Kapazität bei einem Überlauf.
Zwischen zwei Startcodes ist dieser Zeitpunkt ein gewichtetes Mittel
beider Ankunftszeiten. Selbst ein angenommener Fehler von **einem ganzen
90-kHz-Takt pro Startcode** kann ihn höchstens um einen Takt verschieben.
Die beiden Befunde bleiben bestehen. Die weiteren sieben mehrdeutigen
Ströme scheitern bei der Belegung ausschließlich an AU 0 und nur bei
einem Anfangsintervall von drei Halbbildperioden.

Bei **MCP10 CCETT** fehlen für AU 1 selbst bei durchgehender Höchstrate
7,28 Takte bis zur vollständigen Ankunft der Bilddaten. Der
größte Ratenfehler liegt erst zwischen den Bildstartcodes 2 und 3.
Er kann den früheren Unterlauf nicht erklären.

Bei **NTR Skipped V3** fehlen in den Intervallen nach AU 0, 20 und 41
rechnerisch 7.199,8, 3.599,488 und 3.599,8 Takte. Das entspricht bei
25 Bildern/s fast genau zwei, einer und einer Bildperiode. Jeder Sprung
folgt auf das erste Bild einer Gruppe. Ein lokaler Gegenversuch ließ
den Prüfer bei diesen drei Bildern entsprechend länger warten. Dann
passt die Ankunft aller Startcodes bei konstanter Höchstrate in ein
gemeinsames Zeitfenster von 0,984 Takten. Die benötigten Daten waren
jeweils erst beim letzten dieser Prüftermine vollständig vorhanden.
Trotzdem lag die Belegung vor der ersten Entnahme weiter um 19.922,79
Bit über der Grenze. Zudem zeigt `temporal_reference` gemäß
[H.262 §6.3.9](https://www.itu.int/rec/dologin_pub.asp?id=T-REC-H.262-201202-T%21Amd4%21PDF-E&lang=e&type=items#page=64)
keine solchen Wartezeiten an. Der Gegenversuch erklärt das Muster der
Ratenabweichungen, bleibt aber eine Hypothese. Der Prüfer fügt bei
diesem Strom keine Bildperioden hinzu.

### Ratenabweichungen und Quantisierung

Für 28 Ströme überschreitet die aus den Zeitangaben berechnete Rate bei
allen zulässigen Anfangsintervallen mindestens einmal die angegebene
Höchstrate. Die folgenden fünf brauchen selbst bei der günstigsten
Anfangszeit mindestens einen zusätzlichen Takt. Die rechte Spalte
berücksichtigt auch die Summe über mehrere aufeinanderfolgende Intervalle.

| Strom | Größtes Defizit je Intervall in Takten | Größtes kumuliertes Defizit in Takten |
| --- | ---: | ---: |
| NTR Skipped V3 | 7.199,800 | 14.400,296 |
| MCP10 CCETT | 989,000 | 989,000 |
| GI From Tape | 0,962 | 2,497 |
| TCEH Conf2 | 0,960 | 1,032 |
| ATT Mismatch | 0,800 | 1,000 |

Bei den übrigen **23** liegt das Maximum der kumulierten Überschreitung
unter einem Takt. Ein separater Test prüft die Hypothese einer konstanten
Rate (CBR) mit einer gemeinsamen Zeitlage für alle Bildstartcodes.
Bei **20** passt die signalisierte Höchstrate. Bei **GI 9** passt
eine um etwa 139 bis 164 Bit/s niedrigere konstante Rate. Das liegt
innerhalb der [400-Bit/s-Stufung des Headerfelds](https://www.itu.int/rec/dologin_pub.asp?id=T-REC-H.262-201202-T%21Amd4%21PDF-E&lang=e&type=items#page=55).
Bei **GI 6** und **TI CL 2** passt keine konstante Rate bis zur
Obergrenze. Lässt man den ersten Startcode versuchsweise weg,
passen bei beiden die restlichen
Ankunftszeiten zur Höchstrate. Diese Beobachtung grenzt die Abweichung
auf den Einstieg ein. Sie rechtfertigt kein Überspringen dieser Daten.

Für diesen Test ist `x` die Bitposition am Ende des Bildstartcodes und
`a` seine aus Entnahmezeit und `vbv_delay` berechnete Ankunft in
90-kHz-Takten. Bei konstanter Rate `R` müssen die Werte
`x × 90_000 / R − a` in ein gemeinsames Fenster von weniger als einem
Takt passen. Für eine unbekannte Rate schneiden wir für alle Paare die
offenen Intervalle `((Δa − 1) / Δx, (Δa + 1) / Δx)` für `90_000 / R`
mit dem aus der Höchstrate erlaubten Bereich. Genau ein Takt ist
ein Grenzfall und zählt hier nicht als Treffer. Das ist eine
Sensitivitätsanalyse. Ein endlicher Verzögerungswert belegt keine
konstante Rate. Für die formale Einordnung bleiben die jeweilige
Testvorgabe und die Normfassung abzugleichen.

### Berechnung und Grenzen

- Die Kapazität beträgt `vbv_buffer_size × 16_384` Bit, die maximale
  Eingangsrate `bit_rate_value × 400` Bit/s. Eine Entnahme zählt die
  zugehörigen Header, Nutzdaten, Füllbytes und gegebenenfalls den
  Sequenzendcode mit. Wiederholte Sequenz- oder Gruppenheader setzen den
  Puffer nicht zurück. Der Prüfer schließt die Rechnung am Sequenzende
  oder am Ende der Eingabedatei ab.
- Bei `0xffff` startet die Entnahme mit vollem Puffer. Der Zufluss
  pausiert an der Kapazitätsgrenze. Bei endlichem `vbv_delay` markiert
  das letzte Bit jedes Bildstartcodes den Beginn der jeweiligen
  Verzögerung. Zwischen zwei solchen Punkten ist der Zufluss linear.
  Für das letzte Teilstück prüft das Programm, ob eine Rate **unter**
  der Maximalrate ausreicht. Die langsamste ausreichende Rate minimiert
  die Belegung an allen noch ausstehenden Entnahmezeitpunkten.
- Die [Zeitrechnung](examples/mpml/vbv/timing.rs) verwendet die
  Decodierreihenfolge und die Anzeigedauer nach C.9 bis C.12. Ohne
  vorheriges Referenzbild oder DTS kann der erste Abstand mehrdeutig
  sein. Bei `low_delay` und `0xffff` prüft das Modell nötige Wartezeiten
  anhand der nächsten `temporal_reference`. Bei einem so signalisierten
  großen Bild kann ein endlicher Verzögerungswert laut
  [§6.3.9](https://www.itu.int/rec/dologin_pub.asp?id=T-REC-H.262-201202-T%21Amd4%21PDF-E&lang=e&type=items#page=64)
  unzuverlässig sein. Dann bleibt das Ergebnis ohne anderweitig
  nachweisbaren Verstoß unbestimmt.
- Alle Vergleiche erfolgen mit ganzzahligen Produkten ohne Zwischenrundung.
  `vbv_occupancy_peak_bits` ist die auf ganze Bit aufgerundete höchste
  Belegung der Sequenzen mit bestandener Belegungsprüfung. Der Prüfer
  wertet die Belegung auch bei einer zu hohen Eingangsrate weiter aus.

Bei 23 der 28 Ratenüberschreitungen beträgt die größte fehlende
Übertragungszeit beim günstigsten zulässigen Anfangsintervall weniger
als einen 90-kHz-Takt. Bei fünf beträgt sie mindestens einen Takt.
Für jede Folge aufeinanderfolgender Bildstartcodes vergleicht der Prüfer
die bei maximaler Bitrate benötigte Zeit mit dem signalisierten Abstand.
Er berücksichtigt auch Abweichungen, die sich über mehrere Bilder
addieren. `vbv_rate_subtick` zählt die Fälle unter einem Takt.
`vbv_rate_worst_min_ticks` nennt den höchsten dieser Mindestfehlbeträge
über alle auswertbaren Sequenzen der Datei. Der Hinweis zur Quantisierung
in [C.3.1](https://www.itu.int/rec/dologin_pub.asp?id=T-REC-H.262-201202-T%21Amd4%21PDF-E&lang=e&type=items#page=162)
begründet hier keine pauschale Toleranz. Der strikte Vergleich bleibt
auch bei kleinen Abweichungen sichtbar.

Die [eigenen Grenzfälle](examples/mpml/vbv/tests.rs) prüfen unter anderem
Bruchteile eines Bits, mehrere bereits eingetroffene Startcodes, den
Wechsel der Verzögerungsart, den Sprung von 1023 auf 0 bei
`temporal_reference` und die letzte Entnahme. Die
[Integrationstests](examples/mpml.rs) prüfen
Füllbytes, Sequenzgrenzen und den Vorrang eines Pixelvergleichsfehlers.
In einem zusätzlichen lokalen Lauf stimmte das Gesamturteil für alle
1.600 selbst erzeugten Ströme mit einer separaten Bruchrechnung überein.
353 bestanden, 1.238 verletzten mindestens eine Bedingung und bei neun
hing das Ergebnis vom Zeitintervall am Anfang ab.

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
- Die [Headerprüfung](examples/mpml/headers.rs) prüft ausgewählte Grenzen
  der Signalisierung. Ein Dauerlasttest steht noch aus.
  Rohe Elementarströme liefern keine Transportzeitstempel. Dafür gibt es
  separate [GStreamer-Tests](../gstreamer/tests/reference.rs).

## Lokal wiederholen

Vom Projektstamm aus lassen sich die eigenen Fälle ohne ISO-Material prüfen.
Die externen GStreamer-Vergleiche erzeugen ihre Eingaben bei jedem Lauf neu.

```sh
cargo test --locked --all-features --test mpml --test mpeg1
cargo test --locked --all-features --test video --test bidirectional
cargo test --locked --all-features --test refresh --test prediction --test interlaced
cargo test --locked --all-features --test refresh -- --ignored
cargo test --locked -p gst-plugin-mpeg2rs --test video_parse --test decoder
cargo test --locked -p gst-plugin-mpeg2rs --test decoder -- --ignored
cargo test --locked --all-features --test mpeg1_reference -- --ignored
cargo test --locked -p gst-plugin-mpeg2rs --test mpeg1
cargo test --locked --release --all-features --lib video::decoder::transform -- --include-ignored --nocapture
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
Exitcode 1 für den Serienlauf. Das Rust-Programm verwendet die
Wiedergabeoption und prüft das Profil getrennt. Bei Eingabewarnungen
meldet es nach vollständiger Decodierung Exitcode 2. Der Serienlauf
führt dann den Pixelvergleich aus. Bei erfolgreichem Vergleich steht
`prediction` für eine Überschreitung, `prediction_indeterminate` für
unvollständige Zählhistorie und `profile` für eine Headerverletzung.
`vbv` meldet eine Verletzung der Puffer- oder Ratenbedingungen,
`vbv_indeterminate` einen nicht eindeutig entscheidbaren Fall.
Bei mehreren Befunden gilt diese Reihenfolge. Die Einzelzähler bleiben
sichtbar. Decodier- und Pixelfehler haben Vorrang. Die erwarteten
Anzahlen ersetzen keinen Prüfsummenabgleich.
Einzelne Dateien prüft das [Rust-Programm](examples/mpml.rs) auch direkt.

```sh
benchmarks/target/release/examples/mpml input.m2v
benchmarks/target/release/examples/mpml --vbv-details input.m2v
benchmarks/target/release/examples/mpml input.m2v reference.i420 3 0.10
```

Bei endlichem `vbv_delay` gibt [`--vbv-details`](examples/mpml/vbv/trace.rs)
für jede mögliche Anfangsdauer (`initial_fields`) die Einzelmessungen
auf stderr aus. `vbv_interval` endet am genannten Bildstartcode.
`excess_ticks` ist die bei Höchstrate zusätzlich benötigte Zeit,
`max_lag_ticks` das bisherige Maximum der kumulierten Überschreitung.
`rmax_span_ticks` misst die gesamte Spannweite der Zeitabweichungen
bei konstanter Höchstrate. `vbv_boundary` nennt den Abstand zur
Puffergrenze in Bit und Takten. Liegt der Grenzübertritt außerhalb
des aktuellen Ratenabschnitts, steht dort `outside_segment`. Der
Detailmodus extrapoliert nicht über einen Ratenwechsel. Status und
Pixelvergleich bleiben unverändert. Protokolle lokaler ISO-Läufe
bleiben ebenso wie die Eingabedateien außerhalb von Repository und CI.

Vor einer Konformitätsaussage bleiben die [maßgebliche H.262-Ausgabe](https://www.itu.int/rec/T-REC-H.262/en)
und die Prüfverfahren einschließlich der anwendbaren Berichtigungen zu
[ISO/IEC 13818-4](https://www.iso.org/standard/40092.html) vollständig abzugleichen.
