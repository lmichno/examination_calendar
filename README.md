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
terminy admin group set <uid> 5-8|3|all # grupy zdarzenia Google (domyślnie z tytułu)
terminy admin group rm <uid>           # wróć do grup z tytułu
terminy admin event add|edit|rm        # własne terminy
terminy admin announce ...             # ogłoszenia na górze strony
terminy admin link ...                 # przydatne linki
terminy admin sync [--allow-empty]     # pobierz kanał Google teraz
terminy admin backup <ścieżka>         # spójna kopia bazy
```

Pusty kanał (0 zdarzeń) przy niepustej bazie to błąd: synchronizacja nic nie zmienia, zapisuje `last_error`
(„feed is empty, previously N events”) i zlicza błąd w metrykach, a po zwykłym progu pojawia się baner o
nieaktualnych danych. Świadome wyczyszczenie zdarzeń Google: `terminy admin sync --allow-empty`.

Grupy: tytuł z „GRUPY 5-8”, „GRUPA 3”, „gr. 2-4” albo „gr. 3” przypisuje termin do grup (wielkość liter
bez znaczenia, grupy 1–30); bez oznaczenia termin jest dla wszystkich. Oznaczenie, którego nie da się
zapisać jednym zakresem („GRUPY 1-4, 7”, „GRUPA 3 i 5”, „gr. 2/3”), jest ignorowane: termin widzą wszyscy. Gdy tytuł się myli, `group set` nadpisuje grupy
dla UID, `all` = dla wszystkich. Student wybiera grupę na stronie, a link do subskrypcji ją zawiera.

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
(środowisko `production`), GitHub Release z automatycznymi notatkami. CI (`ci`) na PR-ach buduje obraz bez pushu i uruchamia go (smoke test: `--version`, healthcheck i udana
synchronizacja kanału, co sprawdza też TLS i certyfikaty CA w distroless).

### Pierwsze wydanie

- Pakiet `terminy` w GHCR jest domyślnie prywatny: po pierwszym pushu obrazu ustaw go jako publiczny
  (ustawienia pakietu), inaczej serwer nie pobierze obrazu.
- Jeśli pierwsze wdrożenie padło na `pull` (pakiet był jeszcze prywatny), ustaw pakiet jako publiczny i uruchom
  ponownie sam job `deploy` (Re-run jobs w przebiegu `release`), bez nowego tagu.
- Sekret `DEPLOY_KNOWN_HOSTS` musi mieć postać `[host]:port`, bo port SSH jest niestandardowy, np.
  `[pamelo.pl]:PORT ssh-ed25519 AAAA…` (sam `pamelo.pl ssh-ed25519 …` nie pasuje i weryfikacja klucza hosta odrzuci
  połączenie).
- Krok wdrożenia odrzuca puste `ICS_URL`, `PUBLIC_URL` bez `https://` oraz wartości ze znakami `$`, `#`, backtick
  i nowej linii (compose interpoluje `$` i traktuje `#` jako komentarz w `env_file`).

Licencja: MIT.
