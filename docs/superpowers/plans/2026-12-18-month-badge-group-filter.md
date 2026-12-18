# Licznik miesiąca, poprawki mobilne i filtr grup: plan implementacji

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Badge z liczbą terminów na przycisku następnego miesiąca, czytelny Miesiąc na telefonie, poprawki z review i filtr grup (parser tytułu + nadpisanie przez CLI).

**Architecture:** Nowy czysty moduł `groups.rs` (parser i typ zakresu). `Entry` dostaje efektywne grupy w `agenda::merge`, filtr działa na `Vec<Entry>` przed budową widoków, więc lista, siatka, badge i feed dzielą jedną ścieżkę. Grupa jak `view`: parametr → cookie → redirect. Wszystko SSR, bez JS.

**Tech Stack:** Rust, axum, askama, rusqlite, clap; CSS bez preprocesora.

**Spec:** `docs/superpowers/specs/2026-12-18-month-badge-group-filter-design.md`

## Global Constraints

- Bez JS: CSP zostaje `script-src 'none'`.
- Bez nowych zależności w `Cargo.toml` (parser ręcznie, bez `regex`).
- Tytuł terminu wyświetla się bez zmian (parser go nie przycina).
- Feed bez `?group` = wszystko (stare subskrypcje bez zmian).
- Przed każdym commitem (WSL): `cargo fmt --check`, `cargo clippy --locked --all-targets -- -D warnings`, `cargo test --locked`.
- Komenda bazowa: `MSYS_NO_PATHCONV=1 wsl -d Ubuntu-26.04 bash -lc 'cd /mnt/c/Users/Lukasz/Documents/GitHub/examination_calendar && CARGO_TARGET_DIR=$HOME/target/terminy <cmd>'`; niżej `<cmd>` = sama komenda cargo.
- Commity po angielsku, bez `Co-Authored-By`/„Generated with”. Branch: `feat/month-badge-group-filter`.
- Nazwy miesięcy z wielkiej litery w obu widokach („Styczeń 2027”).

## Review Focus

1. Stare cookie `group=12` po zmianie danych (N spadło do 8): strona nie może pokazać pustej listy bez wyjścia; selektor ma pokazać aktywną grupę 12 i „Wszystkie”. Test w Task 5.
2. Termin z grupami i dopiskiem/nadpisaniem `all`: widoczny dla każdej grupy. Test w Task 3.
3. Tytuł z liczbą niebędącą grupą („Analiza 3, sala 122”, „gr. lab”, „GRUPY” bez liczby): brak grup. Test w Task 1.
4. `?group=abc`, `?group=0`, `?group=-1`: ignorowane, bez cookie. Test w Task 5.
5. Badge liczy po filtrze grupy: student grupy 1 nie widzi „2” przy terminach tylko dla grup 5-8. Test w Task 6.

---

### Task 1: Moduł `groups` (parser i zakres)

**Files:**
- Create: `src/groups.rs`
- Modify: `src/lib.rs` (dodaj `pub mod groups;`)

**Interfaces:**
- Produces:
  - `#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)] pub struct GroupRange { pub from: u8, pub to: u8 }`
  - `impl GroupRange { pub fn contains(self, g: u8) -> bool; pub fn parse_spec(s: &str) -> Option<GroupRange> }` (`"5"`, `"5-8"`, `"5–8"`; 0, odwrócony zakres, śmieci → `None`)
  - `impl Display for GroupRange`: `"5"` gdy from==to, inaczej `"5-8"`
  - `pub fn parse_title(title: &str) -> Option<GroupRange>`

- [ ] **Step 1: Testy jednostkowe w `src/groups.rs` (`#[cfg(test)]`)**

```rust
#[test]
fn parses_title_markers() {
    let r = |a, b| Some(GroupRange { from: a, to: b });
    assert_eq!(parse_title("SO 1, sala 122 - B4 (GRUPY 5-8)"), r(5, 8));
    assert_eq!(parse_title("SO 1 (grupy 1 – 4)"), r(1, 4));
    assert_eq!(parse_title("PO 2 GRUPA 3"), r(3, 3));
    assert_eq!(parse_title("Lab gr. 2-5"), r(2, 5));
    assert_eq!(parse_title("Lab gr.7"), r(7, 7));
    assert_eq!(parse_title("Lab Gr. 7"), r(7, 7));
}

#[test]
fn ignores_non_markers() {
    for t in ["Analiza 3, sala 122 - B4", "gr. lab", "GRUPY", "GRUPY 8-5", "GRUPA 0", "grupowe 3", "integr. 3"] {
        assert_eq!(parse_title(t), None, "{t}");
    }
}

#[test]
fn spec_roundtrip() {
    assert_eq!(GroupRange::parse_spec("5-8").unwrap().to_string(), "5-8");
    assert_eq!(GroupRange::parse_spec("3").unwrap().to_string(), "3");
    assert_eq!(GroupRange::parse_spec("8-5"), None);
    assert_eq!(GroupRange::parse_spec("0"), None);
    assert_eq!(GroupRange::parse_spec("x"), None);
}
```

- [ ] **Step 2: `cargo test --locked groups::` → FAIL (moduł nie istnieje)**

- [ ] **Step 3: Implementacja**

Parser: tytuł do lowercase, szukaj słów `grupy`/`grupa` albo `gr.` na granicy słowa (znak przed nie jest literą; „integr. 3” nie pasuje, „grupowe” nie pasuje, bo po `grup` musi być `y`/`a` i potem nie-litera). Po markerze opcjonalne spacje, liczba, opcjonalnie spacje + `-`/`–` + spacje + liczba. Reszta przez `parse_spec`. Pierwszy pasujący marker wygrywa.

- [ ] **Step 4: `cargo test --locked groups::` → PASS**

- [ ] **Step 5: Commit** `feat(groups): parse group markers from event titles`

---

### Task 2: Nadpisania grup w bazie

**Files:**
- Modify: `src/model.rs`, `src/store.rs`

**Interfaces:**
- Consumes: `GroupRange` (Task 1)
- Produces:
  - `model::GroupOverride { pub google_uid: String, pub groups: Option<GroupRange> }` (`None` = „dla wszystkich”), `Serialize`
  - `Db::set_group_override(&self, uid: &str, groups: Option<GroupRange>) -> Result<()>` (upsert)
  - `Db::delete_group_override(&self, uid: &str) -> Result<bool>` (czy coś usunięto)
  - `Db::group_overrides(&self) -> Result<Vec<GroupOverride>>`

- [ ] **Step 1: Testy w `src/store.rs`**: `group_override_upsert_and_delete` (set `5-8`, set `None` nadpisuje, `group_overrides()` zwraca jeden wpis z `groups: None`, `delete` → `true`, drugi `delete` → `false`); istniejący `migrations_are_idempotent` ma przejść z nową migracją.
- [ ] **Step 2: `cargo test --locked store::` → FAIL**
- [ ] **Step 3: Nowa migracja (kolejny element `MIGRATIONS`):** `CREATE TABLE group_overrides (google_uid TEXT PRIMARY KEY, groups TEXT NOT NULL);` gdzie `groups` to `"all"` albo `GroupRange::to_string()`. Odczyt: nieparsowalna wartość → błąd `StoreError` (nie cichy fallback).
- [ ] **Step 4: `cargo test --locked store::` → PASS**
- [ ] **Step 5: Commit** `feat(store): group overrides table`

---

### Task 3: Grupy w `Entry`, filtr i pomocnicze liczniki

**Files:**
- Modify: `src/agenda.rs`, `src/web.rs`, `src/admin.rs`, `src/ics_export.rs` (tylko wywołania `merge`/konstrukcje `Entry` w testach)

**Interfaces:**
- Consumes: `GroupRange`, `parse_title`, `GroupOverride`
- Produces:
  - `Entry.groups: Option<GroupRange>`
  - `merge(google, extras, notes, overrides: &[GroupOverride]) -> Vec<Entry>`: Google = nadpisanie (po `uid`) jeśli jest, inaczej `parse_title`; extra = `parse_title`
  - `pub fn filter_group(entries: Vec<Entry>, group: Option<u8>) -> Vec<Entry>`: `None` = bez zmian; termin bez grup zawsze zostaje
  - `pub fn max_group(entries: &[Entry], now: DateTime<Utc>, tz: Tz) -> Option<u8>`: maks. `to` wśród nadchodzących (`effective_end > now`)
  - `pub fn count_in_month(entries: &[Entry], year: i32, month: u32, tz: Tz) -> usize`: terminy ze startem (lokalnie) w danym miesiącu
  - `pub fn next_upcoming(entries: &[Entry], now: DateTime<Utc>, tz: Tz) -> Option<&Entry>`
  - `pub fn has_upcoming_in_month(entries: &[Entry], year: i32, month: u32, now: DateTime<Utc>, tz: Tz) -> bool`
  - `pub fn day_genitive(d: NaiveDate) -> String` → `"20 stycznia"` (nowa tablica `MONTHS_GEN`)
  - `MONTHS` z wielkiej litery („Styczeń”); `list_view` etykiety więc też („Styczeń 2027”)
  - `pub fn orphan_overrides<'a>(o: &'a [GroupOverride], google: &[GoogleEvent]) -> Vec<&'a GroupOverride>`

- [ ] **Step 1: Testy w `agenda.rs`:**
  - `merge_uses_override_before_title`: Google „SO 1 (GRUPY 5-8)” + override `None` → `groups == None`; drugi bez override → `Some(5..8)`; extra „Lab gr. 2” → `Some(2..2)`.
  - `filter_group_keeps_ungrouped`: wpisy `[None, 1-4, 5-8]`, `filter_group(_, Some(6))` → tytuły `[None, 5-8]`; `Some(9)` → tylko `None`.
  - `counters`: `count_in_month` dla lutego = liczba lutowych; `has_upcoming_in_month` false, gdy jedyny termin miesiąca minął; `next_upcoming` = najwcześniejszy przyszły; `max_group` ignoruje minione.
  - `day_genitive(2027-01-20) == "20 stycznia"`.
  - Zaktualizuj istniejący test etykiet: `["Przyszły tydzień", "Styczeń 2027", "Luty 2027"]`.
- [ ] **Step 2: `cargo test --locked agenda::` → FAIL**
- [ ] **Step 3: Implementacja + dopasowanie wywołań `merge` w `web.rs` (snapshot czyta też `group_overrides()`), `admin.rs`, testach `ics_export.rs`.** Zachowanie strony jeszcze bez zmian (filtr nieużywany).
- [ ] **Step 4: `cargo test --locked` → PASS (całość)**
- [ ] **Step 5: Commit** `feat(agenda): effective groups, group filter and month counters`

---

### Task 4: CLI `group` i grupy w `list`/`google`

**Files:**
- Modify: `src/admin.rs`
- Test: `tests/admin.rs`

**Interfaces:**
- Consumes: `Db::set_group_override`, `delete_group_override`, `group_overrides`, `orphan_overrides`, `parse_title`
- Produces (CLI):
  - `terminy admin group set <uid> <5-8|5|all>`: UID musi istnieć w Google (ten sam komunikat co przy `note add`); zła wartość → `invalid("Grupy: liczba, zakres a-b albo all")`
  - `terminy admin group rm <uid>`: `false` z bazy → `invalid("Brak nadpisania grup dla UID …")`
  - `admin google` i `admin list`: przy terminie kolumna grup: `gr. 5-8` (z tytułu), `gr. 5-8 (ręcznie)`, `wszyscy (ręcznie)`, nic gdy brak. JSON: pola `groups: "5-8"|null`, `groups_source: "title"|"override"|null`. `list` pokazuje osierocone nadpisania jak osierocone dopiski.

- [ ] **Step 1: Testy w `tests/admin.rs`:** `group_set_and_rm_roundtrip` (seed Google „SO 1 (GRUPY 5-8)”, `google --json` → `groups=="5-8"`, `groups_source=="title"`; `group set <uid> all` → `groups==null`, `groups_source=="override"`; `group rm` → z powrotem `title`); `group_set_rejects_unknown_uid_and_bad_spec` (exit ≠ 0, stderr zawiera „UID” / „Grupy:”).
- [ ] **Step 2: `cargo test --locked --test admin` → FAIL**
- [ ] **Step 3: Implementacja** (`GroupCmd { Set { uid, groups }, Rm { uid } }`, wzorem `NoteCmd`).
- [ ] **Step 4: `cargo test --locked --test admin` → PASS**
- [ ] **Step 5: Aktualizacja `README.md` (sekcja CLI) i `CLAUDE.md` („Dane na produkcji”: przykład `group set`)**
- [ ] **Step 6: Commit** `feat(admin): group overrides and group column in list/google`

---

### Task 5: Wybór grupy na stronie i w feedzie

**Files:**
- Modify: `src/web.rs`, `templates/index.html`, `static/style.css`
- Test: `tests/web.rs`

**Interfaces:**
- Consumes: `filter_group`, `max_group`
- Produces:
  - Parametr `?group=<1..=255>|all`: cookie `group=<n>` (`Max-Age=VIEW_COOKIE_MAX_AGE; Path=/; SameSite=Lax; HttpOnly`), `all` → cookie z `Max-Age=0`; 303 na `/` (z zachowanym poprawnym `month`, jak przy `view`). Zła wartość: brak redirectu, zwykłe renderowanie.
  - `fn cookie_group(headers: &HeaderMap) -> Option<u8>` (wspólny parser cookie z `cookie_view`; wyciągnij `fn cookie_value<'a>(headers, key) -> Option<&'a str>`)
  - Szablon: `groups: Vec<u8>` (1..=max(max_group, wybrana)), `group: Option<u8>`. Rząd `nav.groups` z linkami `?group=all` i `?group=N`, aktywny `aria-current="true"`. Rząd tylko gdy `groups` niepuste albo `group.is_some()`. W nagłówku, gdy `group` ustawiona: `<a href="#grupy">Grupa 5 · zmień</a>` (kotwica do rzędu).
  - `/calendar.ics?group=N` filtruje; `webcal` i `feed_url` w szablonie dostają `?group=N` przy wybranej grupie.

- [ ] **Step 1: Testy w `tests/web.rs`:**
  - `group_param_sets_cookie_and_redirects` (`/?group=5` → 303, `Set-Cookie` zaczyna się od `group=5;`; `/?group=all` → `Max-Age=0`).
  - `invalid_group_param_is_ignored` (`abc`, `0`, `-1` → 200, brak `Set-Cookie`).
  - `group_cookie_filters_list` (Google „SO 1 (GRUPY 1-4)” i „SO 1 (GRUPY 5-8)” + bez grup; cookie `group=6` → body zawiera 5-8 i bez grup, nie zawiera 1-4; zawiera „Grupa 6”).
  - `stale_group_cookie_still_offers_reset` (cookie `group=12`, dane max 8 → body zawiera `?group=12` z `aria-current` i `?group=all`).
  - `group_selector_hidden_without_grouped_events` (seeded bez grup → brak `class="groups"`).
  - `feed_filters_by_group` (`/calendar.ics?group=2` nie zawiera „GRUPY 5-8”, bez parametru zawiera oba).
- [ ] **Step 2: `cargo test --locked --test web` → FAIL**
- [ ] **Step 3: Implementacja** (filtr po `merge`, przed `list_view`/`month_grid`; CSS dla `.groups` jako rząd przycisków ≥44 px wysokości, `flex-wrap`).
- [ ] **Step 4: `cargo test --locked --test web` → PASS**
- [ ] **Step 5: Commit** `feat(web): group selector, group cookie and per-group feed`

---

### Task 6: Miesiąc: badge, linia „brak egzaminów”, lista na telefonie, zachowanie `month`

**Files:**
- Modify: `src/web.rs`, `templates/_month.html`, `templates/index.html`, `static/style.css`
- Test: `tests/web.rs`

**Interfaces:**
- Consumes: `count_in_month`, `has_upcoming_in_month`, `next_upcoming`, `day_genitive`
- Produces (pola `MonthView`): `next_count: usize`, `empty_hint: Option<EmptyHint { date: String /* "20 stycznia" */, month: String /* "2027-01" */ }>`, `entries: Vec<EntryView>` (terminy miesiąca w kolejności, dla wersji mobilnej). `IndexPage.month_q: String` = `""` albo `"&month=YYYY-MM"` gdy w URL był poprawny `month`.

- [ ] **Step 1: Testy w `tests/web.rs`** (zegar testowy: 2027-01-10):
  - `next_month_badge_counts_filtered_entries`: 2 terminy w lutym (jeden „GRUPY 5-8”) → bez cookie `class="badge"` z `2` i `aria-label` zawiera „2 terminy”; z cookie `group=1` → `1`; brak terminów w lutym → brak `class="badge"`.
  - `empty_month_hint`: jedyny termin 2027-02-20 → body zawiera „Brak egzaminów w tym miesiącu” i „20 lutego” oraz `href="/?month=2027-02"`; z `?month=2027-03` → brak podpowiedzi (podpowiedź tylko dla bieżącego miesiąca).
  - `view_switch_keeps_month`: `/?month=2027-03` → body zawiera `href="/?view=list&amp;month=2027-03"` i `href="/?view=month&amp;month=2027-03"`.
  - `month_section_has_mobile_list`: body zawiera `class="mlist"` z tytułem lutowego terminu przy `?month=2027-02`.
- [ ] **Step 2: `cargo test --locked --test web` → FAIL**
- [ ] **Step 3: Implementacja.** Badge: `<a class="btn" …><span class="badge">2</span></a>`, `aria-label="Następny miesiąc, 2 terminy"` (odmiana: 1 termin, 2–4 terminy, 5+ terminów; 12–14 → „terminów”). Linia: `<p class="hint">Brak egzaminów w tym miesiącu · najbliższy: <a href="/?month=2027-02">20 lutego</a></p>`. `_month.html`: po tabeli `<ol class="mlist">` z makrem `row` (przenieś makro do `_row.html` i dołącz w obu) albo `<p class="empty">Brak terminów w tym miesiącu.</p>`. CSS: `.mlist` ukryte >600 px, `.grid` ukryta ≤600 px; badge jako kółko w prawym górnym rogu (`position: absolute` na `.mhead .btn { position: relative }`), kolor `--ac`/`--on`.
- [ ] **Step 4: `cargo test --locked --test web` → PASS**
- [ ] **Step 5: Commit** `feat(web): next-month badge, empty-month hint and mobile month list`

---

### Task 7: Poprawki CSS z review i weryfikacja wizualna

**Files:**
- Modify: `static/style.css`

- [ ] **Step 1: Zmiany:**
  - `@media (max-width: 600px)`: `h1 { font-size: 1.05rem }`; tytuł nie łamie się na >2 linie przy 390 px.
  - Touch targets ≥44 px: `.switch a`, `.mhead .btn`, `.sub summary`, `.groups a` (`min-height: 44px; display: inline-flex; align-items: center`).
  - `code { user-select: all; }`.
  - Nowe zmienne `--wn` (tło) i `--on-wn` (tekst) w obu motywach; `.banner.warning` ich używa. Kontrast tekst/tło ≥4.5:1 w obu motywach (bursztyn, np. jasny: `#8a4b00` na `#fff3d6`; ciemny: `#ffd27a` na `#3a2a00`; sprawdź liczbowo).
- [ ] **Step 2: Lokalny podgląd:** `cargo run -- serve` w WSL z tymczasową bazą (`DATABASE_PATH=/tmp/t.db`; `serve` wymaga `ICS_URL`, użyj publicznego `https://terminy.pamelo.pl/calendar.ics`, który ma już „GRUPY 1-4/5-8”; ewentualnie dodatkowe `admin event add`), podgląd w przeglądarce przy 390×844 i 1440×900 w obu motywach: badge, podpowiedź, lista miesiąca na telefonie, rząd grup, baner ostrzeżenia.
- [ ] **Step 3: Pełne sprawdzenie:** `cargo fmt --check && cargo clippy --locked --all-targets -- -D warnings && cargo test --locked` → zero ostrzeżeń, wszystkie testy PASS.
- [ ] **Step 4: Commit** `style: mobile header, touch targets, warning colour, copyable feed url`
