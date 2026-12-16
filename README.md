# terminy

Publiczny terminarz egzaminów i kolokwiów: lista, siatka miesiąca i kanał iCal.
Jedna binarka Rust (`serve`, `admin`, `healthcheck`): terminy z Google Calendar (iCal) plus własne dane w SQLite.
HTTP jest tylko do odczytu, zapisy idą wyłącznie przez CLI `admin`.

Strona: <https://terminy.pamelo.pl>

## Subskrypcja kanału

Kanał iCal: `https://terminy.pamelo.pl/calendar.ics` (link `webcal://terminy.pamelo.pl/calendar.ics` otwiera
aplikację kalendarza i dodaje subskrypcję). Kalendarz odświeża subskrypcje we własnym tempie, zwykle co kilka godzin.

## Konfiguracja (zmienne środowiskowe)

| Zmienna | Domyślnie | Opis |
|---|---|---|
| `ICS_URL` | brak | adres kanału Google; wymagany dla `serve` i `admin sync` |
| `DATABASE_PATH` | `/data/terminy.db` | plik SQLite (WAL) |
| `PORT` | `8080` | port HTTP |
| `PUBLIC_URL` | `https://terminy.pamelo.pl` | publiczny adres (kanał, linki) |
| `SITE_TITLE` | `Terminy` | tytuł strony |
| `SYNC_INTERVAL` | `300` | co ile sekund pobierać kanał Google |
| `TZ_NAME` | `Europe/Warsaw` | strefa prezentacji |

Logi: JSON na stdout. Endpointy: `/`, `/calendar.ics`, `/healthz`, `/metrics`.

## Rozwój lokalny

```bash
ICS_URL=https://example.com/basic.ics DATABASE_PATH=./dev.db cargo run -- serve
cargo test --locked
cargo fmt --check && cargo clippy --locked --all-targets -- -D warnings
```

## CLI `admin`

Działa na tej samej bazie co serwer (WAL, można równolegle z `serve`):

```bash
terminy admin list [--all] [--json]    # nadchodzące terminy, dopiski, ogłoszenia, linki
terminy admin google [--from DATA]     # zdarzenia z Google (UID do dopisku)
terminy admin note add|edit|rm         # dopiski do zdarzeń Google
terminy admin event add|edit|rm        # własne terminy
terminy admin announce ...             # ogłoszenia na górze strony
terminy admin link ...                 # przydatne linki
terminy admin sync [--allow-empty]     # pobierz kanał Google teraz
terminy admin backup <ścieżka>         # spójna kopia bazy
```

Pusty kanał (0 zdarzeń) przy niepustej bazie to błąd: synchronizacja nic nie zmienia, zapisuje `last_error`
(„feed is empty, previously N events”) i zlicza błąd w metrykach, a po zwykłym progu pojawia się baner o
nieaktualnych danych. Świadome wyczyszczenie zdarzeń Google: `terminy admin sync --allow-empty`.

Szczegóły: `terminy admin <komenda> --help`. Na produkcji wrapper `sudo terminy <komenda>` (patrz `CLAUDE.md`).

## Obraz i wydania

Obraz: `ghcr.io/lmichno/terminy` (distroless, użytkownik 65532, dane w `/data`). Healthcheck definiuje compose:
`["CMD", "terminy", "healthcheck"]`. Aplikacja nie ma własnego limitu na zamykanie, więc przy `docker stop`
działa domyślny `stop_grace_period` compose (10 s).

Wydanie: merge do `main`, potem

```bash
git tag vX.Y.Z && git push origin vX.Y.Z
```

Workflow `release`: test, build i push obrazu (tagi: pełny SHA oraz `vX.Y.Z`), wdrożenie przez SSH
(środowisko `production`), GitHub Release z automatycznymi notatkami. CI (`ci`) na PR-ach buduje obraz bez pushu.

Licencja: MIT.
