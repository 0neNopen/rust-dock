//! What the launcher shows: a grid of apps, or what fits the typed text.

use std::cmp::Reverse;
use std::path::Path;
use std::sync::Arc;

use crate::core::events::Key;
use crate::dock_store::PinnedApp;

/// Apps beside each other in the grid.
pub const COLUMNS: usize = 6;
/// More characters than any name has.
const MAX_QUERY: usize = 128;
/// Nobody scrolls further than this. They type another letter.
const MAX_RESULTS: usize = 40;

/// How a name fits what was typed, from the weakest to the strongest.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Fit {
    /// All letters are there in this order, the first one at the start of a word.
    Scattered,
    /// Somewhere inside of the name.
    Inside,
    /// The file name of the program starts like this: `reg` for Registry Editor.
    ProgramPrefix,
    /// Starts of words: `code`, `vsc` or `vscode` for Visual Studio Code.
    Words,
    /// The file name of the program: `cmd` for Command Prompt.
    Program,
    Prefix,
    Exact,
}

fn lowercase(text: &str) -> Vec<char> {
    // One to one, so that positions stay the same.
    text.chars()
        .map(|c| c.to_lowercase().next().unwrap_or(c))
        .collect()
}

/// Where words start. `PowerPoint 2` has three.
fn word_starts(name: &str) -> Vec<usize> {
    let mut before = ' ';
    let mut starts = Vec::new();
    for (index, c) in name.chars().enumerate() {
        let is_new = !before.is_alphanumeric()
            || (before.is_lowercase() && c.is_uppercase())
            || before.is_numeric() != c.is_numeric();
        if c.is_alphanumeric() && is_new {
            starts.push(index);
        }
        before = c;
    }
    starts
}

/// Whether `typed` consists of the starts of words, in their order. Words may be
/// left out.
fn spells_words(typed: &[char], name: &[char], starts: &[usize]) -> bool {
    // Which lengths of `typed` the words so far can spell.
    let mut spelled = vec![false; typed.len() + 1];
    spelled[0] = true;
    for start in starts {
        for done in (0..typed.len())
            .rev()
            .filter(|done| spelled[*done])
            .collect::<Vec<_>>()
        {
            let common = typed[done..].iter().zip(&name[*start..]);
            let length = common.take_while(|(a, b)| a == b).count();
            spelled[done + 1..=done + length].fill(true);
        }
    }
    spelled[typed.len()]
}

fn contains(name: &[char], typed: &[char]) -> bool {
    name.windows(typed.len()).any(|part| part == typed)
}

/// The length of the shortest part of the name with all letters in this order.
fn spread(typed: &[char], name: &[char], starts: &[usize]) -> Option<usize> {
    let from = |start: usize| {
        let mut letters = typed.iter().peekable();
        for (index, c) in name.iter().enumerate().skip(start) {
            letters.next_if_eq(&c);
            if letters.peek().is_none() {
                return Some(index + 1 - start);
            }
        }
        None
    };
    let begins = starts
        .iter()
        .filter(|start| name.get(**start) == typed.first());
    begins.filter_map(|start| from(*start)).min()
}

/// How well the name of an app, or that of its program, fits. The second value
/// tells apart names that fit alike: smaller is better.
fn fit(query: &str, name: &str, program: &str) -> Option<(Fit, usize)> {
    let typed = lowercase(query.trim());
    if typed.is_empty() {
        return None;
    }
    let (lower, program) = (lowercase(name), lowercase(program));
    let starts = word_starts(name);
    let parts: Vec<&[char]> = typed
        .split(|c| c.is_whitespace())
        .filter(|part| !part.is_empty())
        .collect();
    let letters = parts.concat();
    let every = |fits: &dyn Fn(&[char]) -> bool| parts.iter().all(|part| fits(part));
    let length = lower.len();
    if lower == typed {
        Some((Fit::Exact, length))
    } else if lower.starts_with(&typed) {
        Some((Fit::Prefix, length))
    } else if program == typed {
        Some((Fit::Program, length))
    } else if every(&|part| spells_words(part, &lower, &starts)) {
        Some((Fit::Words, length))
    } else if program.starts_with(&typed) {
        Some((Fit::ProgramPrefix, length))
    } else if every(&|part| contains(&lower, part)) {
        Some((Fit::Inside, length))
    } else {
        spread(&letters, &lower, &starts).map(|spread| (Fit::Scattered, spread))
    }
}

/// The program of an app without its folder and extension. Packaged apps are not
/// started by a program.
fn program_of(app: &PinnedApp) -> &str {
    if app.aumid.is_some() {
        return "";
    }
    let stem = Path::new(&app.exe_path).file_stem();
    stem.and_then(|stem| stem.to_str()).unwrap_or_default()
}

/// The result of a sum such as `18406 * 15`, as it is shown and copied. `None`
/// for any other text, and for a sum without a finite result.
pub fn calculate(text: &str) -> Option<String> {
    let text = text.trim();
    let text = text.strip_prefix('=').unwrap_or(text);
    let text = text.strip_suffix('=').unwrap_or(text);
    let mut sum = Sum {
        text: text.trim_start(),
        depth: 0,
        operators: 0,
    };
    let value = sum.sum()?;
    // A number alone is no sum, and `7-Zip` is a name.
    (sum.text.is_empty() && sum.operators > 0 && value.is_finite()).then(|| written(value))
}

/// Reads a sum from left to right. `text` is what is left of it.
struct Sum<'a> {
    text: &'a str,
    depth: u32,
    operators: u32,
}

impl Sum<'_> {
    /// Far more parentheses than anybody types, but few enough for the stack.
    const MAX_DEPTH: u32 = 64;

    fn skip(&mut self, count: usize) {
        self.text = self.text[count..].trim_start();
    }

    /// Takes the next character if it is one of these.
    fn take(&mut self, wanted: &[char]) -> Option<char> {
        let next = self.text.chars().next().filter(|c| wanted.contains(c))?;
        self.skip(next.len_utf8());
        Some(next)
    }

    fn sum(&mut self) -> Option<f64> {
        let mut value = self.product()?;
        while let Some(operator) = self.take(&['+', '-', '−']) {
            self.operators += 1;
            let other = self.product()?;
            let other = if operator == '+' { other } else { -other };
            let sum = value + other;
            // What is left of 0.1 * 3 - 0.3 is an error of the binary fractions.
            let noise = value.abs().max(other.abs()) * 4.0 * f64::EPSILON;
            value = if sum.abs() < noise { 0.0 } else { sum };
        }
        Some(value)
    }

    fn product(&mut self) -> Option<f64> {
        let mut value = self.signed()?;
        while let Some(operator) = self.take(&['*', '×', '/', '÷', '%']) {
            self.operators += 1;
            let other = self.signed()?;
            value = match operator {
                '*' | '×' => value * other,
                '%' => value % other,
                _ => value / other,
            };
        }
        Some(value)
    }

    fn signed(&mut self) -> Option<f64> {
        let mut is_negative = false;
        while let Some(sign) = self.take(&['+', '-', '−']) {
            is_negative ^= sign != '+';
        }
        let value = self.operand()?;
        Some(if is_negative { -value } else { value })
    }

    fn operand(&mut self) -> Option<f64> {
        if self.take(&['(']).is_some() {
            self.depth += 1;
            if self.depth > Self::MAX_DEPTH {
                return None;
            }
            let value = self.sum()?;
            self.depth -= 1;
            return self.take(&[')']).map(|_| value);
        }
        let is_part = |c: char| c.is_ascii_digit() || c == '.';
        let length = self.text.find(|c| !is_part(c)).unwrap_or(self.text.len());
        let value = self.text[..length].parse().ok()?;
        self.skip(length);
        Some(value)
    }
}

/// A number with 15 digits at most, which are all that are exact.
fn written(value: f64) -> String {
    if value == 0.0 {
        return "0".to_owned();
    }
    let scientific = format!("{:.14e}", value.abs());
    let (digits, exponent) = scientific.split_once('e').unwrap_or((&scientific, "0"));
    let exponent: i32 = exponent.parse().unwrap_or(0);
    let digits = digits.replace('.', "");
    let digits = digits.trim_end_matches('0');
    let sign = if value < 0.0 { "-" } else { "" };
    let point = |whole: &str, rest: &str| match rest {
        "" => format!("{sign}{whole}"),
        _ => format!("{sign}{whole}.{rest}"),
    };
    match exponent {
        0..=14 => {
            let whole = exponent as usize + 1;
            let padded = format!("{digits:0<whole$}");
            point(&padded[..whole], &padded[whole..])
        }
        -6..=-1 => point(
            "0",
            &format!("{}{digits}", "0".repeat(-exponent as usize - 1)),
        ),
        _ => format!("{}e{exponent}", point(&digits[..1], &digits[1..])),
    }
}

/// Something in the launcher that a click or Enter uses.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Item<'a> {
    App(&'a PinnedApp),
    /// Copies the result of a sum.
    Sum(&'a str),
    /// Searches the web for the typed text.
    Web(&'a str),
}

/// Like `Item`, but independent of the lists.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Entry {
    Pinned(usize),
    Installed(usize),
    Sum(String),
    Web,
}

/// Apps below one title in the grid.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Section {
    pub title: &'static str,
    pub start: usize,
    pub len: usize,
}

impl Section {
    pub fn end(&self) -> usize {
        self.start + self.len
    }

    /// The first item of the last row.
    fn last_row(&self) -> usize {
        self.start + (self.len - 1) / COLUMNS * COLUMNS
    }
}

#[derive(Debug, Default)]
pub struct LauncherState {
    query: String,
    pinned: Vec<PinnedApp>,
    installed: Arc<Vec<PinnedApp>>,
    entries: Vec<Entry>,
    selected: Option<usize>,
    offers_web: bool,
}

impl LauncherState {
    pub fn query(&self) -> &str {
        &self.query
    }

    /// Nothing is typed: all apps are shown.
    pub fn is_grid(&self) -> bool {
        self.query.trim().is_empty()
    }

    /// Whether the installed apps are known already.
    pub fn is_indexed(&self) -> bool {
        !self.installed.is_empty()
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn item(&self, index: usize) -> Option<Item<'_>> {
        Some(match self.entries.get(index)? {
            Entry::Pinned(index) => Item::App(self.pinned.get(*index)?),
            Entry::Installed(index) => Item::App(self.installed.get(*index)?),
            Entry::Sum(result) => Item::Sum(result),
            Entry::Web => Item::Web(self.query.trim()),
        })
    }

    pub fn selected(&self) -> Option<usize> {
        self.selected
    }

    /// Returns whether another item is selected now.
    pub fn select(&mut self, index: Option<usize>) -> bool {
        let index = index.filter(|index| *index < self.entries.len());
        std::mem::replace(&mut self.selected, index) != index
    }

    /// The parts of the grid that have apps. There are none while searching.
    pub fn sections(&self) -> Vec<Section> {
        if !self.is_grid() {
            return Vec::new();
        }
        let pinned = Section {
            title: "Pinned",
            start: 0,
            len: self.pinned.len(),
        };
        let all = Section {
            title: "All Apps",
            start: pinned.len,
            len: self.installed.len(),
        };
        let mut sections = vec![pinned, all];
        sections.retain(|section| section.len > 0);
        sections
    }

    /// Starts over with nothing typed.
    pub fn reset(&mut self, offers_web: bool) {
        self.query.clear();
        self.offers_web = offers_web;
        self.selected = None;
        self.refresh();
    }

    /// Takes over the current apps. The same one stays selected.
    pub fn set_apps(&mut self, pinned: &[PinnedApp], installed: Arc<Vec<PinnedApp>>) {
        let selected = self.selected.and_then(|index| match self.item(index)? {
            Item::App(app) => Some((app.id.clone(), index)),
            Item::Sum(_) | Item::Web(_) => None,
        });
        self.pinned = pinned.to_vec();
        self.installed = installed;
        self.refresh();
        if let Some((id, index)) = selected {
            let is_same =
                |index: &usize| matches!(self.item(*index), Some(Item::App(app)) if app.id == id);
            // Apps that are pinned appear twice in the grid.
            let near = Some(index).filter(is_same);
            let same = near.or_else(|| (0..self.entries.len()).find(is_same));
            self.selected = same.or(self.selected);
        }
    }

    fn refresh(&mut self) {
        if self.is_grid() {
            let pinned = (0..self.pinned.len()).map(Entry::Pinned);
            let installed = (0..self.installed.len()).map(Entry::Installed);
            self.entries = pinned.chain(installed).collect();
            self.selected = None;
            return;
        }
        let query = self.query.trim();
        let sum = calculate(query).map(Entry::Sum);
        let web = self.offers_web.then_some(Entry::Web);
        self.entries = sum
            .into_iter()
            .chain(self.search(query))
            .chain(web)
            .collect();
        // Enter opens the best result without a further key.
        self.selected = (!self.entries.is_empty()).then_some(0);
    }

    fn search(&self, query: &str) -> Vec<Entry> {
        let is_pinned = |app: &PinnedApp| self.pinned.iter().any(|pin| pin.id == app.id);
        let pinned = self.pinned.iter().enumerate();
        let installed = self.installed.iter().enumerate();
        let apps = pinned
            .map(|(index, app)| (Entry::Pinned(index), app))
            .chain(
                installed
                    .filter(|(_, app)| !is_pinned(app))
                    .map(|(index, app)| (Entry::Installed(index), app)),
            );
        let mut found: Vec<_> = apps
            .filter_map(|(entry, app)| {
                let (fit, rest) = fit(query, &app.display_name, program_of(app))?;
                let is_pinned = matches!(entry, Entry::Pinned(_));
                let order = (
                    Reverse(fit),
                    !is_pinned,
                    rest,
                    app.display_name.to_lowercase(),
                );
                Some((order, entry))
            })
            .collect();
        found.sort_by(|(a, _), (b, _)| a.cmp(b));
        found.truncate(MAX_RESULTS);
        found.into_iter().map(|(_, entry)| entry).collect()
    }

    /// Adds typed or pasted text. Returns whether anything has changed.
    pub fn insert(&mut self, text: &str) -> bool {
        let before = self.query.len();
        let room = MAX_QUERY.saturating_sub(self.query.chars().count());
        // Only the first line. Control characters belong to shortcuts.
        let line = text.lines().next().unwrap_or_default();
        let line = if self.query.is_empty() {
            line.trim_start()
        } else {
            line
        };
        let typed = line.chars().filter(|c| !c.is_control());
        self.query.extend(typed.take(room));
        self.changed_from(before)
    }

    /// Deletes the last character, or the last word.
    pub fn delete(&mut self, whole_word: bool) -> bool {
        let before = self.query.len();
        if whole_word {
            let rest = self.query.trim_end();
            let end = rest.rfind(char::is_whitespace).map_or(0, |space| space + 1);
            self.query.truncate(end);
        } else {
            self.query.pop();
        }
        self.changed_from(before)
    }

    fn changed_from(&mut self, length: usize) -> bool {
        let is_new = self.query.len() != length;
        if is_new {
            self.refresh();
        }
        is_new
    }

    /// Moves the selection. Returns whether it has moved.
    pub fn step(&mut self, key: Key) -> bool {
        if self.entries.is_empty() {
            return false;
        }
        let last = self.entries.len() - 1;
        let Some(index) = self.selected else {
            let is_arrow = !matches!(key, Key::Enter | Key::Escape | Key::Backspace);
            return is_arrow && self.select(Some(0));
        };
        let next = match key {
            Key::Enter | Key::Escape | Key::Backspace => return false,
            Key::Up | Key::Down if self.is_grid() => self.beside(index, key == Key::Down),
            Key::Up => index.saturating_sub(1),
            Key::Down => (index + 1).min(last),
            Key::Left | Key::Right if !self.is_grid() => return false,
            Key::Left => index.saturating_sub(1),
            Key::Right => (index + 1).min(last),
        };
        self.select(Some(next))
    }

    /// The app above or below another one in the grid, also in the next section.
    fn beside(&self, index: usize, below: bool) -> usize {
        let sections = self.sections();
        let here = sections.iter().position(|section| index < section.end());
        let Some(here) = here else {
            return index;
        };
        let section = sections[here];
        let column = (index - section.start) % COLUMNS;
        if below {
            if index < section.last_row() {
                return (index + COLUMNS).min(section.end() - 1);
            }
            let next = sections.get(here + 1);
            next.map_or(index, |next| (next.start + column).min(next.end() - 1))
        } else {
            if index >= section.start + COLUMNS {
                return index - COLUMNS;
            }
            let previous = here.checked_sub(1).map(|here| sections[here]);
            previous.map_or(index, |previous| {
                (previous.last_row() + column).min(previous.end() - 1)
            })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    fn app(name: &str, exe: &str) -> PinnedApp {
        PinnedApp {
            id: format!("c:\\apps\\{}", name.to_lowercase()),
            exe_path: exe.to_owned(),
            aumid: None,
            display_name: name.to_owned(),
            launch_path: None,
        }
    }

    fn state(pinned: &[&str], installed: &[&str]) -> LauncherState {
        let apps = |names: &[&str]| -> Vec<_> { names.iter().map(|name| app(name, "")).collect() };
        let mut state = LauncherState::default();
        state.set_apps(&apps(pinned), Arc::new(apps(installed)));
        state
    }

    fn names(state: &LauncherState) -> Vec<String> {
        (0..state.len())
            .map(|index| match state.item(index).unwrap() {
                Item::App(app) => app.display_name.clone(),
                Item::Sum(result) => format!("= {result}"),
                Item::Web(query) => format!("web {query}"),
            })
            .collect()
    }

    fn found(state: &mut LauncherState, query: &str) -> Vec<String> {
        state.reset(false);
        state.insert(query);
        names(state)
    }

    fn how(query: &str, name: &str) -> Option<Fit> {
        fit(query, name, "").map(|(fit, _)| fit)
    }

    #[test]
    fn names_fit_from_exact_down_to_scattered_letters() {
        assert_eq!(how("notepad", "Notepad"), Some(Fit::Exact));
        assert_eq!(how("note", "Notepad"), Some(Fit::Prefix));
        assert_eq!(how("visual st", "Visual Studio Code"), Some(Fit::Prefix));
        assert_eq!(how("code", "Visual Studio Code"), Some(Fit::Words));
        assert_eq!(how("tep", "Notepad"), Some(Fit::Inside));
        assert_eq!(how("ntpd", "Notepad"), Some(Fit::Scattered));
        assert_eq!(how("xyz", "Notepad"), None);
        assert!(Fit::Prefix > Fit::Words && Fit::Words > Fit::Inside);
        assert!(Fit::Inside > Fit::Scattered);
    }

    #[test]
    fn initials_and_parts_of_words_count_as_words() {
        for query in ["vsc", "vscode", "vs co", "code visual", "STUDIO", "viscode"] {
            assert_eq!(
                how(query, "Visual Studio Code"),
                Some(Fit::Words),
                "{query}"
            );
        }
        assert_eq!(how("pp", "PowerPoint"), Some(Fit::Words));
        assert_eq!(how("zip", "7-Zip File Manager"), Some(Fit::Words));
        assert_eq!(how("w11", "Windows 11 Update"), Some(Fit::Words));
        assert_eq!(how("cvs", "Visual Studio Code"), None, "in their order");
    }

    #[test]
    fn scattered_letters_start_with_a_word() {
        assert_eq!(how("phtshp", "Adobe Photoshop"), Some(Fit::Scattered));
        // Otherwise, every short text would fit nearly every long name.
        assert_eq!(how("otshp", "Adobe Photoshop"), None);
        let near = fit("ntpd", "Notepad", "").unwrap();
        let far = fit("ntpd", "Network Troubleshooter Pad", "").unwrap();
        assert!(near.1 < far.1);
        let shortest = fit("npd", "Nice Old Paint Nopad", "").unwrap();
        assert_eq!(shortest, (Fit::Scattered, 5));
    }

    #[test]
    fn programs_are_found_by_their_file_name() {
        let programs = [
            app("Registry Editor", "C:\\Windows\\regedit.exe"),
            app("Command Prompt", "C:\\Windows\\System32\\cmd.exe"),
            app("Git CMD", "C:\\Git\\git-cmd.exe"),
        ];
        let mut state = LauncherState::default();
        state.set_apps(&[], Arc::new(programs.to_vec()));
        assert_eq!(found(&mut state, "regedit"), ["Registry Editor"]);
        assert_eq!(found(&mut state, "regedi"), ["Registry Editor"]);
        assert_eq!(found(&mut state, "cmd"), ["Command Prompt", "Git CMD"]);
        // The path of a package says nothing.
        let packaged = PinnedApp {
            aumid: Some("Some.App_1!App".into()),
            ..app("Weather", "C:\\Other\\clock.exe")
        };
        assert_eq!(program_of(&packaged), "");
    }

    #[test]
    fn odd_text_fits_nothing_and_takes_no_time() {
        for query in ["", "   ", "\u{0}", "😀", "ß", "\\", "(((((((("] {
            assert_eq!(fit(query, "Notepad", "notepad"), None, "{query:?}");
        }
        assert_eq!(fit("a", "", ""), None);
        assert_eq!(how("éclair", "Éclair Éditeur"), Some(Fit::Prefix));
        assert_eq!(how("i", "İstanbul"), Some(Fit::Prefix), "as long as before");
        let start = Instant::now();
        let name = "a ".repeat(200);
        fit(&"a".repeat(MAX_QUERY), &name, "");
        fit(&format!("{}b", "a".repeat(MAX_QUERY)), &name, "");
        assert!(start.elapsed() < Duration::from_secs(1));
    }

    #[test]
    fn results_are_ranked_and_pinned_apps_come_first_among_equals() {
        let installed = [
            "Paint",
            "Epic Pen",
            "PC Manager",
            "Snipping Tool",
            "Calculator",
            "Calendar",
            "Camera",
            "Local Calls",
        ];
        let mut state = state(&["Camera"], &installed);
        let ca = found(&mut state, "ca");
        assert_eq!(ca[0], "Camera", "pinned");
        assert_eq!(ca[1..4], ["Calendar", "Calculator", "Local Calls"]);
        assert_eq!(ca.iter().filter(|name| *name == "Camera").count(), 1);
        assert_eq!(found(&mut state, "calc"), ["Calculator"]);
        assert_eq!(found(&mut state, "p")[0], "Paint");
        assert!(found(&mut state, "qqq").is_empty());
        let many: Vec<String> = (0..200).map(|i| format!("App {i}")).collect();
        let many: Vec<&str> = many.iter().map(String::as_str).collect();
        assert_eq!(
            found(&mut self::state(&[], &many), "app").len(),
            MAX_RESULTS
        );
    }

    #[test]
    fn sums_follow_the_usual_order_of_operations() {
        for (sum, result) in [
            ("18406 * 15", "276090"),
            ("1+2*3", "7"),
            ("(1+2)*3", "9"),
            ("10-4-3", "3"),
            ("100/10/5", "2"),
            ("17 % 5", "2"),
            ("2 * 17 % 5", "4"),
            ("-3 + 5", "2"),
            ("2*-3", "-6"),
            ("2--3", "5"),
            ("-(2+3)*2", "-10"),
            ("((((1+1))))", "2"),
            ("3 × 4 ÷ 2 − 1", "5"),
            ("= 2 + 2", "4"),
            ("2+2=", "4"),
            ("\t7\u{a0}+ 1 ", "8"),
        ] {
            assert_eq!(calculate(sum).as_deref(), Some(result), "{sum}");
        }
    }

    #[test]
    fn decimals_are_written_as_people_expect() {
        for (sum, result) in [
            ("0.1+0.2", "0.3"),
            ("1.1*3", "3.3"),
            ("0.1*3-0.3", "0"),
            ("1-0.9", "0.1"),
            ("4.35*100", "435"),
            (".5+.25", "0.75"),
            ("5.*2", "10"),
            ("1/3", "0.333333333333333"),
            ("2/3", "0.666666666666667"),
            ("1/1000000", "0.000001"),
            ("1/10000000", "1e-7"),
            ("0*-5", "0"),
            ("999999999999999+0", "999999999999999"),
            ("999999999999999+1", "1e15"),
            ("123456789*987654321", "1.21932631112635e17"),
            ("-1.5*1", "-1.5"),
            ("120*1", "120"),
        ] {
            assert_eq!(calculate(sum).as_deref(), Some(result), "{sum}");
        }
    }

    #[test]
    fn everything_else_is_no_sum() {
        for text in [
            "", " ", "=", "365", "-5", "(5)", "7-Zip", "R 4.6.1", "notepad", "C++", "1+", "*2",
            "1 2", "1+2)", "(1+2", "()", "()+1", "1..2+1", ".+1", "1,5*2", "1e5+1", "0x10+1",
            "2(3+4)", "10/0", "0/0", "5%0", "1/(2-2)", "１+１", "+", "--",
        ] {
            assert_eq!(calculate(text), None, "{text}");
        }
    }

    #[test]
    fn huge_sums_neither_overflow_nor_exhaust_the_stack() {
        let nines = "9".repeat(400);
        assert_eq!(calculate(&format!("{nines}*{nines}")), None);
        assert_eq!(calculate(&format!("{nines}-{nines}")), None);
        assert_eq!(calculate(&("9".repeat(300) + "*10")).unwrap(), "1e301");
        let nested = |depth: usize| "(".repeat(depth) + "1+1" + &")".repeat(depth);
        assert_eq!(calculate(&nested(50)).unwrap(), "2");
        assert_eq!(calculate(&nested(100_000)), None);
        assert_eq!(calculate(&("-".repeat(100_000) + "1+1")).unwrap(), "2");
        assert_eq!(calculate(&"1+".repeat(100_000)), None);
        // Parentheses beside each other are not nested.
        assert_eq!(calculate(&("(1)+".repeat(100) + "1")).unwrap(), "101");
    }

    #[test]
    fn a_sum_comes_before_the_apps_and_the_web_after_them() {
        let mut state = state(&[], &["7-Zip", "Calculator"]);
        state.reset(true);
        assert_eq!(names(&state), ["7-Zip", "Calculator"], "the grid");
        assert_eq!(state.selected(), None);
        state.insert("7");
        assert_eq!(names(&state), ["7-Zip", "web 7"]);
        assert_eq!(state.selected(), Some(0));
        state.insert("*6 ");
        assert_eq!(names(&state), ["= 42", "web 7*6"]);
        state.reset(false);
        state.insert("weather");
        assert!(state.is_empty());
        assert_eq!(state.selected(), None);
        assert!(!state.step(Key::Down));
    }

    #[test]
    fn text_is_typed_and_deleted() {
        let mut state = state(&[], &["Paint"]);
        state.reset(false);
        assert!(!state.insert("  "), "no text starts with a space");
        assert!(!state.insert("\u{1b}\u{8}\t\r"), "keys are no text");
        assert!(state.insert("pä int\nsecond line"));
        assert_eq!(state.query(), "pä int");
        assert!(state.delete(false));
        assert_eq!(state.query(), "pä in");
        assert!(state.delete(true));
        assert_eq!(state.query(), "pä ");
        assert!(state.delete(true));
        assert_eq!(state.query(), "");
        assert!(!state.delete(true) && !state.delete(false));
        assert!(state.is_grid());
        state.insert(&"x".repeat(1000));
        assert_eq!(state.query().len(), MAX_QUERY);
        assert!(!state.insert("y"));
    }

    fn walk(state: &mut LauncherState, keys: &[Key]) -> Option<usize> {
        for key in keys {
            state.step(*key);
        }
        state.selected()
    }

    #[test]
    fn arrows_walk_through_both_sections_of_the_grid() {
        use Key::{Down, Left, Right, Up};
        // 8 pinned apps in two rows, and 20 others in four.
        let names: Vec<String> = (0..20).map(|i| format!("App {i:02}")).collect();
        let names: Vec<&str> = names.iter().map(String::as_str).collect();
        let mut state = state(&names[..8], &names);
        assert_eq!(state.sections().len(), 2);
        assert_eq!(walk(&mut state, &[Key::Enter]), None, "nothing is selected");
        assert_eq!(walk(&mut state, &[Down]), Some(0));
        assert_eq!(walk(&mut state, &[Up]), Some(0));
        assert_eq!(walk(&mut state, &[Left]), Some(0));
        assert_eq!(walk(&mut state, &[Right, Right, Right]), Some(3));
        // The second row is shorter, and so the last app is the nearest.
        assert_eq!(walk(&mut state, &[Down]), Some(7));
        assert_eq!(walk(&mut state, &[Down]), Some(8 + 1));
        assert_eq!(walk(&mut state, &[Up]), Some(7));
        assert_eq!(walk(&mut state, &[Up]), Some(1));
        assert_eq!(walk(&mut state, &[Down, Down, Down]), Some(8 + 6 + 1));
        assert_eq!(walk(&mut state, &[Down, Down, Down]), Some(8 + 18 + 1));
        assert_eq!(walk(&mut state, &[Right]), Some(27), "the last app");
        assert_eq!(walk(&mut state, &[Up, Right, Right]), Some(8 + 12 + 3));
        assert_eq!(walk(&mut state, &[Down]), Some(27));
        state.select(Some(8));
        assert_eq!(walk(&mut state, &[Left]), Some(7));
    }

    #[test]
    fn arrows_walk_down_the_list_of_results() {
        use Key::{Down, Left, Right, Up};
        let mut state = state(&[], &["Paint", "Paint 3D", "Painter"]);
        state.reset(true);
        state.insert("paint");
        assert_eq!(state.len(), 4);
        assert_eq!(walk(&mut state, &[Down, Down]), Some(2));
        assert!(!state.step(Left) && !state.step(Right));
        assert_eq!(walk(&mut state, &[Down, Down, Down]), Some(3));
        assert_eq!(walk(&mut state, &[Up; 9]), Some(0));
        assert!(state.sections().is_empty());
        state.insert(" 3");
        assert_eq!(state.selected(), Some(0));
    }

    #[test]
    fn a_new_index_keeps_the_text_and_the_selected_app() {
        let mut state = state(&["Word"], &["Excel", "Word"]);
        state.reset(false);
        state.select(Some(2));
        let apps = ["Access", "Excel", "Word"]
            .map(|name| app(name, ""))
            .to_vec();
        let pinned = [app("Word", "")];
        state.set_apps(&pinned, Arc::new(apps));
        assert_eq!(names(&state), ["Word", "Access", "Excel", "Word"]);
        assert_eq!(state.selected(), Some(0), "the same app");
        state.select(Some(2));
        state.set_apps(&pinned, Arc::new(vec![app("Word", "")]));
        assert_eq!(state.selected(), None, "Excel is gone");
        state.insert("wo");
        state.set_apps(&[], Arc::new(vec![app("Wordpad", ""), app("Word", "")]));
        assert_eq!(state.query(), "wo");
        assert_eq!(names(&state), ["Word", "Wordpad"]);
        assert_eq!(state.selected(), Some(0));
        state.select(Some(99));
        assert_eq!(state.selected(), None);
    }
}
