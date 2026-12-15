# Terminy: publiczny terminarz kierunku (projekt)

Data: 2026-12-15. Autor decyzji: Łukasz (starosta). Tam, gdzie decyzję podjął Claude, jest dopisek *(decyzja Claude'a)*.

## 1. Po co

Łukasz prowadzi terminy (kolokwia, egzaminy, poprawy) w Google Calendar udostępnionym studentom.
Część studentów nie potrafi go dodać ani odczytać. Potrzebna jest prosta, publiczna strona
`https://terminy.pamelo.pl`, na której każdy w kilka sekund, z telefonu i bez konta, widzi, co go czeka i kiedy.

Google Calendar zostaje **głównym źródłem** i miejscem wpisywania terminów. Strona to jego czytelne
odbicie plus rzeczy, których w Google nie ma (dopiski, dodatkowe terminy, ogłoszenia, linki).

## 2. Cele, nie-cele, anty-cele

**Cele**
- Publiczny podgląd bez logowania: lista chronologiczna i siatka miesiąca, z przełącznikiem.
- Synchronizacja z publicznym kanałem iCal Google Calendar.
- Cztery rodzaje własnych danych w SQLite na VPS: dopiski do terminów z Google, dodatkowe terminy,
  ogłoszenia (baner), stałe linki.
- Edycja wyłącznie przez CLI na serwerze (Łukasz albo Claude przez `ssh vps`).
- Połączony kanał `/calendar.ics` (Google + dodatkowe terminy) do subskrypcji w telefonie.
- Codzienny backup SQLite resticiem, razem z resztą serwera.
- Repo publiczne, tylko `main`, wydania przez tagi `v*`, odporne na obcych.

**Nie-cele**
- Panel admina w przeglądarce, konta użytkowników, logowanie.
- Zapisywanie czegokolwiek z powrotem do Google.
- Powiadomienia push i e-maile.
- Obsługa wielu kierunków lub roczników (jedna instancja = jeden kalendarz).
- Dashboard w Grafanie.

**Anty-cele (porażka, nawet jeśli działa)**
- Jakakolwiek ścieżka zapisu przez HTTP.
- Ciche pokazywanie nieaktualnych danych: jeśli synchronizacja nie działa, strona to mówi.
- Strona wolna albo ciężka na telefonie (cel: < 50 KB HTML+CSS, bez frameworka JS).
- Edycja wymagająca ręcznego SQL-a albo restartu.

## 3. Ograniczenia

- VPS `pamelo.pl` zarządzany przez prywatne repo `vps-iac` (Ansible + GitHub Actions). Konfiguracja serwera
  zmienia się wyłącznie przez CI. **Wyjątek (świadoma decyzja Łukasza):** dane aplikacji (SQLite) zmienia się
  na serwerze przez CLI, poza CI. Ten wyjątek trzeba dopisać do `CLAUDE.md` obu repo.
- Kontrakt aplikacji z vps-iac (spec vps-iac, sekcja 7): obraz w GHCR (publiczny), logi JSON na stdout,
  brak `ports:`, sieć `proxy` dla Caddy, sieć `metrics` dla VictoriaMetrics, `/metrics` niedostępne z zewnątrz.
- Kanał źródłowy (publiczny, bez sekretu):
  `https://calendar.google.com/calendar/ical/8df767378929040f6bc60ac686eb6e0c031ae51ba57a2ee33e8d8ef4b583cd36%40group.calendar.google.com/public/basic.ics`.
  Stan z 2026-12-15: 29 wydarzeń, wszystkie z godziną, bez `RRULE`. Sala jest zwykle w tytule
  (np. „PO 2, sala 404 - B5”). Strefa `Europe/Warsaw`.
- Repo kalendarza jest publiczne, więc nie może zawierać sekretów ani szczegółów serwera (IP, port SSH).

## 4. Rozważone podejścia

| Wariant | Za | Przeciw |
|---|---|---|
| **A. Rust, jedna binarka** (axum + askama + rusqlite) | Obraz ~15 MB, RAM ~10 MB, brak runtime'u; typy i kompilator łapią błędy pisane przez AI; jedna binarka = serwer + sync + CLI | Wolniejszy build CI (potrzebny cache), wolniejsze iteracje |
| B. TypeScript (Hono + better-sqlite3) | Najszybciej się pisze, znany stack | Obraz ~150 MB, zależności npm się zmieniają, więcej błędów w runtime |
| C. Generator statyczny + Caddy file_server | Zero procesu w runtime | Timer, regeneracja po edycji, wolumen z plikami; Caddy w vps-iac nie ma dziś file_server |

**Wybrano A** (Łukasz). Aplikacja ma działać miesiącami bez dotykania, więc liczy się mała powierzchnia i kompilator.

## 5. Aplikacja

### 5.1 Binarka i tryby

Jedna binarka `terminy`:
- `terminy serve`: serwer HTTP plus zadanie synchronizacji w tle.
- `terminy admin <komenda>`: CLI na tej samej bazie (patrz 5.6).

Konfiguracja przez zmienne środowiskowe (żadna nie jest sekretem):
`ICS_URL`, `DATABASE_PATH` (domyślnie `/data/terminy.db`), `PORT` (domyślnie 8080), `SYNC_INTERVAL` (domyślnie 300 s),
`PUBLIC_URL` (`https://terminy.pamelo.pl`), `TZ_NAME` (`Europe/Warsaw`), `SITE_TITLE`.

Stos: axum, tokio, askama (szablony kompilowane), rusqlite (`bundled`), chrono + chrono-tz, crate do parsowania
i generowania iCal *(wybór konkretnego crate'a należy do wykonawcy)*, reqwest z rustls, tracing z formatem JSON.

### 5.2 Synchronizacja z Google

- Co `SYNC_INTERVAL` pobiera `ICS_URL` z `If-None-Match`/`If-Modified-Since`. Timeout 20 s.
- Pobrane wydarzenia trafiają w jednej transakcji do tabeli `google_events`, która zostaje zastąpiona w całości.
  Surowy ICS zapisuje się w `sync_state`, żeby po restarcie bez Google strona miała dane.
- `RRULE` rozwijamy na wystąpienia w oknie −1 rok / +1 rok *(decyzja Claude'a: dziś ich nie ma, ale wpisanie zajęć
  cyklicznych nie może popsuć strony)*. Wydarzenia całodniowe są obsługiwane.
- Błąd pobrania lub parsowania nie czyści danych. Zapisuje `last_error`, a strona pokazuje
  „Ostatnia aktualizacja: <czas>” i ostrzeżenie, jeśli ostatni sukces był ponad 1 h temu.
- `admin sync` wymusza synchronizację od razu. Serwer czyta z bazy przy każdym żądaniu, więc nie trzeba niczego przeładowywać.

### 5.3 Model danych (SQLite)

Migracje wbudowane w binarkę, uruchamiane przy starcie (`PRAGMA user_version`). WAL, `foreign_keys=ON`.

- `google_events(uid, recurrence_id, title, starts_at, ends_at, all_day, location, description)`, klucz `(uid, recurrence_id)`.
- `notes(id, google_uid, text, created_at, updated_at)`: dopisek przypięty do `uid` z Google (do wszystkich wystąpień).
  Jeśli wydarzenia nie ma już w Google, dopisek jest „osierocony”: nie znika i nie jest pokazywany na stronie,
  a `admin list` go oznacza.
- `extra_events(id, title, starts_at, ends_at, all_day, location, description, created_at, updated_at)`: dodatkowe terminy.
- `announcements(id, text, level[info|warning], starts_at, ends_at)`: baner widoczny w oknie dat.
  Bez `ends_at` wisi do usunięcia.
- `links(id, label, url, position)`: stałe linki w stopce.
- `sync_state(id=1, etag, last_modified, raw_ics, last_success_at, last_error, last_error_at)`.

Czasy przechowywane w UTC, prezentowane w `Europe/Warsaw`.

### 5.4 HTTP (tylko odczyt)

| Ścieżka | Co |
|---|---|
| `GET /` | Strona główna: baner, widok listy albo miesiąca, linki, stopka z czasem synchronizacji |
| `GET /?view=list\|month` | Wybór widoku: ustawia cookie `view` (1 rok) i przekierowuje na `/` |
| `GET /?month=2027-01` | Nawigacja w siatce miesiąca |
| `GET /calendar.ics` | Połączony kanał iCal: Google + dodatkowe terminy, dopiski dołączone do `DESCRIPTION` |
| `GET /healthz` | 200, gdy baza działa (nie zależy od Google) |
| `GET /metrics` | Prometheus: `terminy_sync_last_success_timestamp`, `terminy_sync_errors_total`, `terminy_events{source}` |
| `GET /static/*` | CSS i ikona, z hashem w nazwie, `Cache-Control: immutable` |

Inne metody niż GET/HEAD zwracają 405. Nagłówki: CSP bez inline JS, `X-Content-Type-Options`, `Referrer-Policy`.
Strona `/` ma `Cache-Control: max-age=60`.

### 5.5 Widoki

Obie wersje renderuje serwer, bez frameworka JS.
- **Lista (domyślnie na telefonie):** najbliższe terminy pogrupowane „Ten tydzień / Przyszły tydzień / <miesiąc>”.
  Przy terminie: dzień, godzina, miejsce, odliczanie („jutro”, „za 3 dni”), dopisek. Dodatkowe terminy mają
  znacznik „dodatkowe”. Minione terminy są zwinięte w `<details>`.
- **Siatka miesiąca (domyślnie na komputerze):** tydzień od poniedziałku, skrócone tytuły w komórkach,
  dzisiejszy dzień wyróżniony, poprzedni/następny miesiąc. Szczegóły terminu w `<details>` w komórce *(decyzja Claude'a: bez JS)*.
- **Domyślny widok bez cookie:** serwer wysyła oba widoki, a CSS `@media (min-width: 900px)` pokazuje siatkę, w przeciwnym razie listę.
  Z cookie `view` serwer wysyła tylko wybrany widok.
- Przełącznik „Lista / Miesiąc” to zwykłe linki `?view=`. Przycisk „Dodaj do swojego kalendarza” prowadzi do
  `webcal://terminy.pamelo.pl/calendar.ics` i ma krótką instrukcję dla Androida/iOS.
- **Makiety z rozmowy (zaakceptowane):**
  - Lista: nagłówek „Terminy · <kierunek>”, pod nim baner ogłoszenia, wiersze z kolumną daty (skrót dnia + numer)
    i treścią (tytuł, „godzina · miejsce · za N dni”, dopisek mniejszą czcionką).
    Na dole przyciski „Dodaj do kalendarza”, „Minione (N)” oraz linki w stopce.
  - Siatka: nagłówek „<Miesiąc rok>” ze strzałkami, 7 kolumn pn–nd, w komórce numer dnia i obcięte etykiety terminów.
  - Wizualnie: płasko, bez cieni i gradientów, cienkie obramowania, jeden kolor akcentu. Wykonawca dopracowuje
    szczegóły w tych granicach.
- Język polski, tryb jasny i ciemny (`prefers-color-scheme`), dostępność: semantyczny HTML, kontrast AA.

### 5.6 CLI `admin`

Każda komenda działa w jednej transakcji, waliduje dane wejściowe i wypisuje wynik (`--json` dla Claude'a).

```
terminy admin list [--all] [--json]                 # wszystko: google, dodatkowe, dopiski (z oznaczeniem osieroconych), ogłoszenia, linki
terminy admin google [--from DATE] [--json]         # terminy z Google z ich uid (do przypinania dopisków)
terminy admin note add <uid> <tekst> | edit <id> <tekst> | rm <id>
terminy admin event add --title T --date YYYY-MM-DD [--time HH:MM] [--end ...] [--place P] [--desc D]
terminy admin event edit <id> [te same flagi] | rm <id>
terminy admin announce add <tekst> [--level warning] [--from DATE] [--until DATE] | edit | rm
terminy admin link add <etykieta> <url> [--position N] | edit | rm
terminy admin sync                                   # synchronizacja z Google od razu
terminy admin backup <ścieżka>                       # spójna kopia bazy (SQLite online backup API)
```

`rm` usuwa od razu, bez kosza *(decyzja Claude'a: każda noc ma kopię w resticu, a CLI używa tylko Łukasz i Claude)*.

### 5.7 Obraz i uruchomienie

- Multi-stage: build `x86_64-unknown-linux-musl`, obraz końcowy `gcr.io/distroless/static:nonroot`
  *(decyzja Claude'a)*. Binarka ma też podkomendę `healthcheck` do `HEALTHCHECK` w compose, bo distroless nie ma curl.
- Kontener: użytkownik nonroot, `read_only: true`, wolumen `/data` dla bazy (katalog w obrazie należy do nonroot, żeby nowy wolumen dziedziczył właściciela), `cap_drop: ALL`, `no-new-privileges`.
- Obraz: `ghcr.io/lmichno/terminy`, tagi `vX.Y.Z` i `sha-<commit>`.

## 6. Repo `examination_calendar` (publiczne)

- **Gałęzie:** jedyną trwałą gałęzią jest `main`. Krótkie gałęzie robocze (Claude zgodnie ze swoimi zasadami)
  łączy się z `main` przez PR; Łukasz może pushować na `main` bezpośrednio.
- **Ruleset `main`:** zakaz force-push i usuwania, wymagany zielony check CI dla PR-ów. Bypass ma tylko administrator
  repo (Łukasz), więc obcy mogą co najwyżej otworzyć PR, którego nie zmergują.
- **Ruleset tagów `v*`:** tworzyć może tylko administrator; zakaz usuwania i nadpisywania.
- **Actions:** domyślne uprawnienia `GITHUB_TOKEN` tylko do odczytu, akcje przypięte do SHA,
  workflow z forków wymagają zatwierdzenia, Dependabot dla `cargo` i `github-actions`.
- **Środowisko `production`:** trzyma klucz SSH do deployu i jest dostępne tylko z tagów `v*`.
  Workflow PR-ów nie ma do niego dostępu.
- **Workflow:**
  - `ci.yml` (push na `main`, PR): `cargo fmt --check`, `clippy -D warnings`, testy, build obrazu bez publikacji.
  - `release.yml` (tag `v*`): testy → build → push do GHCR (`vX.Y.Z`, `sha-…`) → deploy przez SSH (6.1) →
    GitHub Release z automatycznymi notatkami.
- **Wersjonowanie:** SemVer. Łukasz (albo Claude po zgodzie) robi `git tag vX.Y.Z && git push origin vX.Y.Z`.
- Plik `SECURITY.md` i licencja *(Łukasz wybiera licencję; domyślnie MIT)*.

### 6.1 Deploy

Tak jak w secretgoals: `ssh deploy@<vps> prod < app.env`. Własny klucz terminów ma forced command przypięty
do aplikacji `terminy`, więc tym kluczem nie da się wdrożyć secretgoals. `app.env` jest generowany w workflow
i nie leży w repo. Zawiera `IMAGE_TAG` (pełny SHA commita, tak jak w secretgoals) oraz zmienne z 5.1.
`ICS_URL` i reszta to **zmienne** (nie sekrety) środowiska `production` *(decyzja Claude'a: kanał jest publiczny,
ale podmiana nie wymaga commita, a ID kalendarza nie siedzi w kodzie)*. Skrypt waliduje plik, robi
`docker compose pull` i `up -d --wait` z rollbackiem do poprzedniego `app.env`, tak jak dziś.
Host i port SSH oraz klucz są w sekretach środowiska `production`.
Po pierwszym pushu pakiet GHCR trzeba ręcznie ustawić jako publiczny (Łukasz).

## 7. Zmiany w `vps-iac` (prywatne)

Każda zmiana zaczyna się od testu w `verify.yml`, który dziś pada (zasada RED z CLAUDE.md vps-iac).

1. **`apps` dostaje typ.** Dla terminów nowy wpis, np.:
   ```yaml
   - name: terminy
     kind: single            # jeden kontener; secretgoals = kind: fullstack (domyślny)
     image: ghcr.io/lmichno/terminy
     port: 8080
     data_volume: true       # wolumen /data
     backup: sqlite          # zamiast postgres
     envs:
       - { name: prod, domain: terminy.pamelo.pl }
   ```
2. **Caddyfile.j2:** dla `kind: single` cały ruch idzie do `<app>-<env>-app:<port>`, `/metrics*` daje 404,
   bez `/api` i bez `/collect` (Faro).
3. **compose.yml.j2:** gałąź `single`: jeden serwis `app`, sieci `proxy` i `metrics`, wolumen `/data`,
   etykieta `pamelo.backup=sqlite`, hardening z 5.7.
4. **Scrape VictoriaMetrics:** job `terminy-prod-app` (generowany z `apps`, jak dziś).
5. **Deploy:** `deploy_app.py` dostaje aplikację jako argument z forced command (`deploy_app.py terminy`),
   a środowisko z `SSH_ORIGINAL_COMMAND`. Oba są walidowane względem listy wygenerowanej z `apps`.
   Walidacja `app.env` jest zależna od typu: `fullstack` wymaga `POSTGRES_PASSWORD` jak dziś, `single` nie.
   `IMAGE_TAG` = 40-znakowy SHA dla obu. **Osobny klucz SSH na aplikację**, każdy z forced command przypiętym
   do swojej aplikacji *(decyzja Claude'a: klucz z publicznego repo nie może wdrożyć secretgoals)*.
   Zachowanie secretgoals bez zmian, `tests/test_deploy_app.py` rozszerzone o typ `single`.
6. **Backup:** `pamelo-backup.sh` dla kontenerów z `pamelo.backup=sqlite` uruchamia
   `docker exec <c> terminy admin backup /data/backup.db`, kopiuje plik do `/var/backups/sqlite/<app>-<env>.db`
   i dołącza ten katalog do restica. Naprawić błąd, przez który skrypt pada na `app.env` bez bazy Postgres.
   Dopisać procedurę odtwarzania do `docs/runbooks/restore.md`.
7. **Wrapper dla edycji:** `/usr/local/bin/terminy` na serwerze (`exec docker exec -i terminy-prod-app-1 terminy admin "$@"`,
   wymaga sudo). Claude edytuje przez `ssh vps 'sudo terminy note add …'`.
8. **Alerty Grafany:** `terminy-down` (brak `up` przez 5 min) i `terminy-sync-stale`
   (`time() - terminy_sync_last_success_timestamp > 3h`) na istniejący kontakt e-mail.
9. **DNS:** rekordy A/AAAA `terminy.pamelo.pl` w OVH (ręcznie, Łukasz).
10. **Dokumentacja:** `CLAUDE.md` (wyjątek „dane aplikacji przez CLI”), runbook nowej aplikacji, spec sekcja 7 (typ `single`).

## 8. Kolejność wdrożenia

1. Repo kalendarza: szkielet, CI, rulesety, aplikacja z testami (parsowanie ICS na fixture z prawdziwego kanału, widoki, CLI).
2. DNS `terminy.pamelo.pl` ustawiony **przed** merge'em vps-iac, żeby Caddy od razu dostał certyfikat.
3. vps-iac PR 1: parametryzacja (punkty 1–7, 9–10), **bez alertów**. Merge przez Łukasza → CI wdraża infrastrukturę.
   Do pierwszego deployu Caddy zwraca 502, to oczekiwane.
4. Sekrety i zmienne środowiska `production`, pierwszy tag `v0.1.0` → deploy, ustawienie pakietu GHCR jako publicznego.
5. vps-iac PR 2: alerty (punkt 8) i blok `verify.yml --tags terminy` jako obowiązkowy. Dopiero teraz, bo wcześniej
   alerty i verify z definicji padają *(decyzja Claude'a: prościej niż flaga „deployed”)*.
6. Weryfikacja: `verify.yml --tags terminy`, strona z telefonu, subskrypcja iCal, test odtworzenia bazy z restica.

## 9. Pozostawione wykonawcy

Konkretne crate'y (iCal, metryki), struktura modułów, dokładny wygląd CSS w granicach makiet z rozmowy,
treść komunikatów, nazwy flag CLI w granicach 5.6, szczegóły testów.
