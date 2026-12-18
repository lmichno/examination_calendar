# Licznik następnego miesiąca, poprawki mobilne i filtr grup

Data: 2026-12-18. Rozszerza `2026-12-15-terminy-design.md`.

## Cel

Student na telefonie ma jak najszybciej zobaczyć **swoje** terminy. Zewnętrzne review UI/UX wskazało trzy problemy:
pusty bieżący miesiąc na PC bez wskazówki, że coś jest dalej, nieczytelny widok Miesiąc na telefonie i drobne
niewygody. Do tego terminy coraz częściej są dzielone na grupy („SO 1 … (GRUPY 5-8)”), a podział wraca co sesję.

## Cele i non-goals

- Cele: licznik terminów na przycisku następnego miesiąca; widok Miesiąc czytelny na telefonie; filtr grup
  z parserem tytułu i nadpisaniem przez CLI; poprawki z review (niżej).
- Non-goals: panel admina w przeglądarce (dalej tylko CLI, decyzja Łukasza z 2026-12-18); karta „Najbliższy egzamin”
  (lista i tak zaczyna się od najbliższego); deduplikacja sali w tytule (to dane w Google, nie kod); skrót miesiąca
  przy dniach spoza miesiąca.
- Anty-cel: użytkownik nie może się pogubić, który miesiąc albo którą grupę ogląda. Dlatego nie skaczemy
  automatycznie do miesiąca z terminami, a aktywny filtr grupy jest stale widoczny.
- Bez JS: dalej `script-src 'none'`, wszystko SSR + CSS + linki/cookie.

## Podejścia

Pusty miesiąc:
1. Domyślnie miesiąc z najbliższym terminem: łatwo się pogubić (odrzucone przez Łukasza).
2. Lista domyślnie też na PC: traci siatkę na dużym ekranie.
3. **Wybrane:** bieżący miesiąc + kółko z liczbą terminów następnego miesiąca na przycisku › + linia
   „brak egzaminów · najbliższy: <data>”, gdy w bieżącym miesiącu nie ma już nadchodzących terminów.

Grupy:
1. Tylko parser tytułu: zero pracy, ale literówka w kalendarzu = brak filtra.
2. Tylko tagowanie przez CLI: dokładne, ale każdy termin ręcznie.
3. **Wybrane:** parser tytułu + nadpisanie przez CLI per UID Google.

Mobile Miesiąc: kropki z kotwicami pod siatką (propozycja review) vs **wybrane:** na ≤600 px widok Miesiąc
renderuje listę terminów danego miesiąca (to samo makro `row`) z nawigacją ‹ ›, bez siatki. Prostsze i czytelniejsze.

## Projekt

### 1. Miesiąc

- Siatka startuje od bieżącego miesiąca (bez zmian, `?month=` jak dziś).
- Przycisk › dostaje badge (kółko w rogu) z liczbą terminów w następnym miesiącu, po filtrze grupy. 0 = brak badge.
  `aria-label` przycisku zawiera liczbę („Następny miesiąc, 2 terminy”).
- Gdy oglądany miesiąc to bieżący i nie ma w nim nadchodzących terminów, a istnieje jakiś przyszły: linia pod
  nagłówkiem „W grudniu brak egzaminów · najbliższy: 20 stycznia” z linkiem do `?month=` tego terminu.
- ≤600 px: w sekcji Miesiąc zamiast `table.grid` lista terminów miesiąca (oba warianty w HTML, CSS wybiera,
  jak dziś `.both`). Przy pustym miesiącu komunikat „Brak terminów w tym miesiącu”.

### 2. Poprawki z review

- Linki przełącznika Lista/Miesiąc zachowują `month` (przekierowanie w `web.rs` już to obsługuje).
- Mobile: mniejszy `h1` (tytuł nie łamie się na 3 linie), touch targets ≥44 px (`.switch a`, ‹ ›, „Jak to działa?”).
- `user-select: all` na `<code>` z URL-em feedu.
- `.banner.warning` w osobnym kolorze ostrzegawczym (bursztyn), czytelnym w obu motywach (kontrast WCAG AA),
  odróżnialnym od `--ac`.
- Jedna konwencja wielkości liter nazw miesięcy w obu widokach (wielka litera: „Styczeń 2027”).

### 3. Filtr grup

Parser (case-insensitive, na tytule; tytuł wyświetla się bez zmian):

- `GRUPY a-b`, `GRUPA c`, `gr. a-b`, `gr. c`; myślnik `-` lub `–`, dowolne spacje wokół.
- Wynik: zakres `a..=b` (pojedyncza grupa = `c..=c`) albo brak (termin dla wszystkich). Odwrócony zakres
  albo 0 = brak.
- Działa dla terminów z Google i własnych (`extra_events`). Dla własnych zmienia się tytuł, nadpisania nie ma.

Nadpisanie (CLI, tylko terminy Google, przypięte do UID jak dopiski):

```
terminy admin group set <uid> 5-8     # zakres albo pojedyncza grupa
terminy admin group set <uid> all     # dla wszystkich mimo oznaczenia w tytule
terminy admin group rm <uid>          # wraca wynik parsera
```

- Nowa migracja: tabela `group_overrides(google_uid TEXT PRIMARY KEY, groups TEXT NOT NULL)`.
- `admin list` i `admin google` pokazują efektywne grupy i źródło (tytuł / nadpisanie); nadpisanie dla UID,
  którego nie ma w Google, jest oznaczane jak osierocony dopisek.

Strona:

- Rząd przycisków „Wszystkie 1 2 … N”, N = najwyższy numer grupy wśród nadchodzących terminów. Rząd jest tylko,
  gdy któryś nadchodzący termin ma grupy.
- `?group=5` / `?group=all` ustawia cookie (jak `view`) i przekierowuje; nieprawidłowa wartość ignorowana.
- Z wybraną grupą: terminy innych grup ukryte, terminy bez grup widoczne. Filtr dotyczy listy, siatki, minionych
  i badge'a. W nagłówku stale „Grupa 5 · zmień”.
- Feed: `/calendar.ics?group=5` filtruje tak samo; link „Dodaj do kalendarza” i URL w instrukcji zawierają
  wybraną grupę. Feed bez parametru = wszystko (stare subskrypcje bez zmian). Cache feedu musi uwzględniać parametr.

## Ograniczenia

- Bez JS, bez nowych zależności, jeśli da się bez nich (parser ręcznie albo istniejącymi crate'ami).
- Testy: parser (tabela przypadków), filtr, badge/licznik, migracja, CLI `group`, feed z `group`.
- Wdrożenie jak zawsze: PR → merge (Łukasz) → tag `v*` po zgodzie.

## Do decyzji implementującego

- Dokładne kolory i rozmiary w CSS (w granicach kontrastu AA).
- Struktura kodu parsera i miejsce filtra (`agenda.rs` vs nowy moduł).
- Nazwa cookie grupy i jej `Max-Age` (domyślnie jak `view`).
