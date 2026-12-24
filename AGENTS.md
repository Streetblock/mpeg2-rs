# mpeg2-rs

Dieses eigenständige Projekt entwickelt die Rust-Crate `mpeg2`. Der aktuelle
Funktionsumfang und ein Beispiel stehen in der [README](README.md).
Lies vor Änderungen die betroffene Implementierung und ihre Tests.

## Zusammenarbeit

- KI darf im vereinbarten Umfang selbstständig implementieren, Tests schreiben,
  Reviews unterstützen und Committexte formulieren. Menschen verantworten
  Entwurf, Prüfung, Rechte am Code und Freigabe. Erläutere Entscheidungen,
  Testbefunde und verbleibende Unsicherheiten.
- Halte Änderungen klein. Begründe neue Abhängigkeiten anhand von Nutzen,
  Alternativen, Lizenz und Auswirkungen auf den Build. Stimme größere
  Architekturänderungen und neue Laufzeitabhängigkeiten vorher ab.
- Prüfe vor Beiträgen an andere Projekte deren eigene KI- und Beitragsregeln.
  Veröffentliche Pakete oder Beiträge nur auf ausdrücklichen Auftrag.
- Umgehe keine Git-Hooks oder CI-Prüfungen. Beschreibe einen Fehlschlag
  mit dem geprüften Stand und dem Befehl, der ihn reproduziert.

## Parser und Lizenz

- Halte den Paketkern in `no_std` ohne Heap und Laufzeitabhängigkeiten. Nutze
  geliehene Daten und begrenzte Puffer. Trenne Transport, Codec und Container.
  Datei-, Netzwerk- und GStreamer-APIs gehören in Adapter. Behandle ungültige
  oder abgeschnittene Eingaben ohne Panik. Siehe [Architektur](README.md#architecture).
- Behalte `#![forbid(unsafe_code)]` im Parser und dokumentiere die öffentliche
  API mit Beispielen. Belege Formatentscheidungen mit Normabschnitten.
- Nutze `mpeg2ts-reader` und `mpeg-ts` als unabhängige Referenzen in Tests,
  Beispielen und Benchmarks. Halte öffentliche Typen und Fehler in eigener Hand.
- Eigene Quellen stehen unter `MIT OR Apache-2.0`. Bewahre fremde Lizenzhinweise.
  Implementiere aus Spezifikationen und selbst erstellten Tests. Verwende
  MPL-/LGPL-Implementierungen als externe Vergleichsprogramme. Übernimm ihren
  Code auch nicht durch KI-Umschreibung.

## Prüfen

Ergänze pro Verhaltensänderung Tests für den Normalfall und die relevanten
Fehlerfälle. Belege Fehlerbehebungen mit einem Regressionstest. Führe für
Codeänderungen im Projektstamm aus und melde ausgelassene Prüfungen.

```sh
cargo fmt --all -- --check
cargo clippy --locked --workspace --all-targets --all-features -- -D warnings
cargo test --locked --workspace --all-features
```

- Prüfe Änderungen am Kern auch auf einem Ziel ohne `std`. Beachte die
  [Plattformtests](README.md#portability) für Linux, FreeBSD, Windows und macOS.
- Prüfe Parseränderungen zusätzlich mit Fuzzing. Halte reproduzierbare
  Minimalfälle fest. Vergleiche Paketgrenzen, Nutzdaten und bei Zeitfunktionen
  die Zeitstempel automatisiert mit einer unabhängigen Referenz, etwa GStreamer
  oder FFmpeg. Prüfe je nach Änderung auch Synchronisationsverlust und Dateiende.
- Miss Änderungen an häufig ausgeführten Pfaden mit denselben Eingabedaten vor
  und nach dem Umbau. Vergleiche Durchsatz und Speicherbedarf automatisiert und
  untersuche Regressionen. Dokumentiere bei neuen Pfaden den Ausgangswert.
  Für die Paketkennung siehe [PID-Benchmark](README.md#benchmark).
- Halte ISO-Prüfdateien, Referenzprogramme und daraus erzeugte Bilddaten
  außerhalb des Repositories. Kein ISO-Material in CI, Artefakten oder
  KI-Eingaben. Nutze für automatisierte Tests eigene, reproduzierbare
  Vektoren. Der [ISO-Vergleich](benchmarks/CONFORMANCE.md) läuft nur lokal.
- Prüfe bei Abhängigkeitsänderungen und vor Releases die Lizenzen automatisiert
  mit `cargo deny --workspace --locked check licenses`, damit das Plugin erfasst ist.
  Prüfe außerdem die Hinweise für ausgelieferte
  Drittkomponenten. Kontrolliere das Paket vor Freigabe mit `cargo package`.
