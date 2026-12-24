//! What the launcher shows: a grid of apps, or what fits the typed text.

use std::borrow::Cow;
use std::cmp::Reverse;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use crate::core::events::Key;
use crate::core::symbol::Symbol;
use crate::core::system_catalog::{SystemEntry, CATALOG};
use crate::dock_store::PinnedApp;

/// Apps beside each other in the grid.
pub const COLUMNS: usize = 6;
/// More characters than any name has.
const MAX_QUERY: usize = 128;
/// Nobody scrolls further than this. They type another letter.
const MAX_RESULTS: usize = 40;
const MAX_FILES: usize = 12;
/// With fewer letters, other words and package names would fit by accident.
const MIN_WORD: usize = 3;
/// Every folder has files that start with some letter.
const MIN_FILE: usize = 2;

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

/// Whether a word of this text starts like that. Both are in lowercase.
fn has_word(text: &str, start: &str) -> bool {
    text.split(|c: char| !c.is_alphanumeric())
        .any(|word| word.starts_with(start))
}

/// The same for a compound such as `AcerCareCenter`, where a word may also go on in the
/// next one: `care`, and `acercare`.
fn has_part(compound: &str, start: &[char]) -> bool {
    let lower = lowercase(compound);
    let mut starts = word_starts(compound).into_iter();
    starts.any(|index| lower[index..].starts_with(start))
}

/// How well something fits. The second value tells apart what fits alike: smaller is
/// better.
type Score = (Fit, usize);

/// The typed text, ready to be compared with many names.
struct Query {
    /// All of it in lowercase, and its words.
    typed: Vec<char>,
    parts: Vec<Vec<char>>,
    letters: Vec<char>,
    /// The same as strings.
    text: String,
    words: Vec<String>,
}

impl Query {
    /// `None` if nothing is typed.
    fn new(text: &str) -> Option<Self> {
        let typed = lowercase(text.trim());
        let parts = typed.split(|c| c.is_whitespace());
        let parts: Vec<Vec<char>> = parts
            .filter(|part| !part.is_empty())
            .map(<[char]>::to_vec)
            .collect();
        (!parts.is_empty()).then(|| Self {
            letters: parts.concat(),
            text: typed.iter().collect(),
            words: parts.iter().map(|part| part.iter().collect()).collect(),
            typed,
            parts,
        })
    }

    /// Compares it with a name, and with the name of a program.
    fn fit(&self, name: &str, program: &str) -> Option<Score> {
        let (lower, program) = (lowercase(name), lowercase(program));
        let every = |fits: &dyn Fn(&[char]) -> bool| self.parts.iter().all(|part| fits(part));
        let fit = if lower == self.typed {
            Fit::Exact
        } else if lower.starts_with(&self.typed) {
            Fit::Prefix
        } else if program == self.typed {
            Fit::Program
        } else {
            let starts = word_starts(name);
            if every(&|part| spells_words(part, &lower, &starts)) {
                Fit::Words
            } else if program.starts_with(&self.typed) {
                Fit::ProgramPrefix
            } else if every(&|part| contains(&lower, part)) {
                Fit::Inside
            } else {
                let spread = spread(&self.letters, &lower, &starts)?;
                return Some((Fit::Scattered, spread));
            }
        };
        Some((fit, lower.len()))
    }

    /// Compares it with the other words for something. They count as much as the name of
    /// a program.
    fn fit_words(&self, entry: &SystemEntry) -> Option<Score> {
        let is_found = |word: &String| {
            let mut words = entry.words();
            has_word(&entry.name.to_lowercase(), word) || words.any(|text| has_word(text, word))
        };
        let fit = if entry.words().any(|word| word == self.text) {
            Fit::Program
        } else if self.letters.len() >= MIN_WORD && self.words.iter().all(is_found) {
            Fit::ProgramPrefix
        } else {
            return None;
        };
        Some((fit, entry.name.chars().count()))
    }

    fn fit_entry(&self, entry: &SystemEntry) -> Option<Score> {
        let own = self.fit(entry.name, entry.action.program());
        // A few letters are somewhere in most of these names.
        let weakest = match self.letters.len() {
            0..=2 => Fit::ProgramPrefix,
            3 => Fit::Inside,
            _ => Fit::Scattered,
        };
        let own = own.filter(|(fit, _)| *fit >= weakest);
        better(own, self.fit_words(entry))
    }

    /// Compares it with what its maker calls a packaged app: `AcerCareCenterS` for Care
    /// Center. The maker alone is not enough.
    fn fit_package(&self, app: &PinnedApp) -> Option<Score> {
        let (maker, package) = package_of(app)?;
        if self.letters.len() < MIN_WORD {
            return None;
        }
        let is_own = |part: &Vec<char>| has_part(package, part);
        let is_known = |part: &Vec<char>| {
            is_own(part) || has_part(&app.display_name, part) || has_part(maker, part)
        };
        let is_fit = self.parts.iter().any(is_own) && self.parts.iter().all(is_known);
        is_fit.then(|| (Fit::ProgramPrefix, app.display_name.chars().count()))
    }

    /// Compares it with a file, whose name can have many words. So every part of it has
    /// to be there as it is.
    fn fit_file(&self, file: &LocalFile) -> Option<Fit> {
        let name = lowercase(file.name());
        if name[..file.stem().chars().count()] == self.typed {
            return Some(Fit::Exact);
        }
        if name.starts_with(&self.typed) {
            return Some(Fit::Prefix);
        }
        let starts = word_starts(file.name());
        let is_word =
            |part: &Vec<char>| starts.iter().any(|start| name[*start..].starts_with(part));
        if self.parts.iter().all(is_word) {
            return Some(Fit::Words);
        }
        let mut parts = self.parts.iter();
        parts
            .all(|part| contains(&name, part))
            .then_some(Fit::Inside)
    }

    fn fit_app(&self, app: &PinnedApp) -> Option<Score> {
        let own = self.fit(&app.display_name, program_of(app));
        better(own, self.fit_package(app))
    }
}

/// The one that fits better, and of two alike the shorter one.
fn better(a: Option<Score>, b: Option<Score>) -> Option<Score> {
    let scores = a.into_iter().chain(b);
    scores.max_by_key(|(fit, rest)| (*fit, Reverse(*rest)))
}

/// The program of an app without its folder and extension. Packaged apps are not
/// started by a program.
fn program_of(app: &PinnedApp) -> &str {
    if is_packaged(app) {
        return "";
    }
    let stem = Path::new(&app.exe_path).file_stem();
    stem.and_then(|stem| stem.to_str()).unwrap_or_default()
}

/// Only the ID of a packaged app has the form `family!app`.
fn is_packaged(app: &PinnedApp) -> bool {
    app.aumid.as_deref().is_some_and(|id| id.contains('!'))
}

/// The maker and the name of a package: `AcerIncorporated.AcerCareCenterS_48frkmn4z8aw4`.
fn package_of(app: &PinnedApp) -> Option<(&str, &str)> {
    let (family, _) = app.aumid.as_deref()?.split_once('!')?;
    let (name, _hash) = family.split_once('_')?;
    name.split_once('.')
}

// ----- files --------------------------------------------------------------

/// A folder that the launcher looks into.
#[derive(Debug, PartialEq, Eq)]
pub struct Folder {
    pub path: PathBuf,
    /// As the user knows it, such as `Documents › Thesis`.
    pub name: String,
}

/// A file or a folder of the user.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LocalFile {
    pub folder: Arc<Folder>,
    file_name: String,
    is_folder: bool,
}

impl LocalFile {
    pub fn new(folder: Arc<Folder>, file_name: String, is_folder: bool) -> Self {
        Self {
            folder,
            file_name,
            is_folder,
        }
    }

    pub fn path(&self) -> PathBuf {
        self.folder.path.join(&self.file_name)
    }

    pub fn is_folder(&self) -> bool {
        self.is_folder
    }

    /// In lowercase, and empty for a folder.
    fn extension(&self) -> String {
        let extension = Path::new(&self.file_name).extension();
        let extension = extension.filter(|_| !self.is_folder);
        extension.map_or(String::new(), |e| e.to_string_lossy().to_lowercase())
    }

    /// Explorer never shows the extension of these.
    fn is_shortcut(&self) -> bool {
        matches!(&*self.extension(), "lnk" | "url")
    }

    /// As Explorer shows it, but always with the extension of a real file.
    pub fn name(&self) -> &str {
        let hidden = if self.is_shortcut() { 4 } else { 0 };
        &self.file_name[..self.file_name.len() - hidden]
    }

    /// The name without the extension, which hardly anyone types.
    fn stem(&self) -> &str {
        let stem = Path::new(&self.file_name).file_stem();
        let stem = stem.filter(|_| !self.is_folder);
        stem.and_then(|stem| stem.to_str())
            .unwrap_or(&self.file_name)
    }

    pub fn symbol(&self) -> Symbol {
        match &*self.extension() {
            _ if self.is_folder => Symbol::Folder,
            "png" | "jpg" | "jpeg" | "gif" | "webp" | "bmp" | "svg" | "heic" | "avif" | "tif"
            | "tiff" | "ico" => Symbol::Picture,
            "mp3" | "wav" | "flac" | "m4a" | "ogg" | "opus" | "aac" | "wma" => Symbol::Music,
            "mp4" | "mkv" | "mov" | "avi" | "webm" | "wmv" | "m4v" => Symbol::Play,
            "url" => Symbol::Globe,
            _ => Symbol::File,
        }
    }
}

// ----- sums ---------------------------------------------------------------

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
    /// A page of the Windows settings, a tool, or a way to end the session.
    System(&'static SystemEntry),
    File(&'a LocalFile),
    /// Copies the result of a sum.
    Sum(&'a str),
    /// Searches the web for the typed text.
    Web(&'a str),
}

impl Item<'_> {
    /// By which it is found again in another list.
    fn id(&self) -> Option<Cow<'_, str>> {
        match self {
            Self::App(app) => Some(Cow::Borrowed(&app.id)),
            Self::System(entry) => Some(Cow::Borrowed(entry.name)),
            Self::File(file) => Some(file.path().to_string_lossy().into_owned().into()),
            Self::Sum(_) | Self::Web(_) => None,
        }
    }
}

/// Like `Item`, but independent of the lists.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Entry {
    Pinned(usize),
    Installed(usize),
    /// Its place in the catalog.
    System(usize),
    File(usize),
    Sum(String),
    Web,
}

/// What is below one title.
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
    /// The newest first.
    files: Arc<Vec<LocalFile>>,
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
            Entry::System(index) => Item::System(CATALOG.get(*index)?),
            Entry::File(index) => Item::File(self.files.get(*index)?),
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

    /// The parts with a title. Among the results, only files have one, and what follows
    /// them.
    pub fn sections(&self) -> Vec<Section> {
        let section = |title, is_part: fn(&Entry) -> bool| {
            let start = self.entries.iter().position(is_part)?;
            let entries = self.entries[start..].iter();
            let len = entries.take_while(|entry| is_part(entry)).count();
            Some(Section { title, start, len })
        };
        let sections = if self.is_grid() {
            [
                section("Pinned", |entry| matches!(entry, Entry::Pinned(_))),
                section("All Apps", |entry| matches!(entry, Entry::Installed(_))),
            ]
        } else {
            let files = section("Files & Folders", |entry| matches!(entry, Entry::File(_)));
            let web = section("Web", |entry| matches!(entry, Entry::Web));
            [files, files.and(web)]
        };
        sections.into_iter().flatten().collect()
    }

    /// Starts over with nothing typed.
    pub fn reset(&mut self, offers_web: bool) {
        self.query.clear();
        self.offers_web = offers_web;
        self.selected = None;
        self.refresh();
    }

    /// Takes over the current apps. The same item stays selected.
    pub fn set_apps(&mut self, pinned: &[PinnedApp], installed: Arc<Vec<PinnedApp>>) {
        self.replace(|state| {
            state.pinned = pinned.to_vec();
            state.installed = installed;
        });
    }

    /// Takes over the current files, the newest first. The same item stays selected.
    pub fn set_files(&mut self, files: Arc<Vec<LocalFile>>) {
        self.replace(|state| state.files = files);
    }

    fn id_of(&self, index: usize) -> Option<String> {
        Some(self.item(index)?.id()?.into_owned())
    }

    fn replace(&mut self, change: impl FnOnce(&mut Self)) {
        let selected = self.selected.map(|index| (index, self.id_of(index)));
        change(self);
        self.refresh();
        if let Some((index, id @ Some(_))) = selected {
            let is_same = |index: &usize| self.id_of(*index) == id;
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
        let sum = calculate(self.query.trim()).map(Entry::Sum);
        let (mut found, mut files) = (Vec::new(), Vec::new());
        if let Some(query) = Query::new(&self.query) {
            found = self.search(&query);
            files = self.search_files(&query);
        }
        if !files.is_empty() {
            // Letters that are there by accident must not come before a file that fits.
            found.retain(|(fit, _)| *fit > Fit::Scattered);
        }
        let found = found.into_iter().map(|(_, entry)| entry);
        let web = self.offers_web.then_some(Entry::Web);
        let entries = sum.into_iter().chain(found).chain(files).chain(web);
        self.entries = entries.collect();
        // Enter opens the best result without a further key.
        self.selected = (!self.entries.is_empty()).then_some(0);
    }

    /// The apps, each one once, and where they are.
    fn apps(&self) -> impl Iterator<Item = (Entry, &PinnedApp)> {
        let is_pinned = |app: &PinnedApp| self.pinned.iter().any(|pin| pin.id == app.id);
        let pinned = self.pinned.iter().enumerate();
        let installed = self.installed.iter().enumerate();
        let installed = installed.filter(move |(_, app)| !is_pinned(app));
        pinned
            .map(|(index, app)| (Entry::Pinned(index), app))
            .chain(installed.map(|(index, app)| (Entry::Installed(index), app)))
    }

    /// The apps, settings and tools that fit, from the best one on.
    fn search(&self, query: &Query) -> Vec<(Fit, Entry)> {
        let is_named = |app: &PinnedApp, name: &str| app.display_name.eq_ignore_ascii_case(name);
        let is_app = |entry: &SystemEntry| self.apps().any(|(_, app)| is_named(app, entry.name));
        let apps = self.apps().filter_map(|(place, app)| {
            let entry = CATALOG.iter().find(|entry| is_named(app, entry.name));
            let words = entry.and_then(|entry| query.fit_entry(entry));
            let score = better(query.fit_app(app), words)?;
            let is_pinned = matches!(place, Entry::Pinned(_));
            Some((score, (false, !is_pinned), &*app.display_name, place))
        });
        let system = CATALOG.iter().enumerate().filter_map(|(index, entry)| {
            let score = query.fit_entry(entry)?;
            // Nobody wants to be sent to sleep by the first letters of another name.
            let is_last = entry.action.ends_session() && score.0 < Fit::Exact;
            let place = Entry::System(index);
            (!is_app(entry)).then_some((score, (is_last, true), entry.name, place))
        });
        let mut found: Vec<_> = apps.chain(system).collect();
        found.sort_by_cached_key(|((fit, rest), group, name, place)| {
            let is_system = matches!(place, Entry::System(_));
            (Reverse(*fit), *group, *rest, is_system, name.to_lowercase())
        });
        found.truncate(MAX_RESULTS);
        let found = found.into_iter();
        found.map(|((fit, _), .., place)| (fit, place)).collect()
    }

    /// The files that fit, from the best one on. Of those that fit equally well, the
    /// newest comes first.
    fn search_files(&self, query: &Query) -> Vec<Entry> {
        if query.letters.len() < MIN_FILE {
            return Vec::new();
        }
        // An app has no need of its shortcut on the desktop.
        let is_app = |file: &LocalFile| {
            let name = file.name().to_lowercase();
            file.is_shortcut()
                && self
                    .apps()
                    .any(|(_, app)| app.display_name.to_lowercase() == name)
        };
        let files = self.files.iter().enumerate();
        let mut found: Vec<_> = files
            .filter_map(|(index, file)| {
                let fit = query.fit_file(file)?;
                (!is_app(file)).then_some((Reverse(fit), index))
            })
            .collect();
        found.sort_unstable();
        found.truncate(MAX_FILES);
        let found = found.into_iter();
        found.map(|(_, index)| Entry::File(index)).collect()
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
            return key.is_arrow() && self.select(Some(0));
        };
        let next = match key {
            Key::Enter | Key::Escape | Key::Backspace | Key::Delete => return false,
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
                Item::System(entry) => format!("[{}]", entry.name),
                Item::File(file) => format!("{}/{}", file.folder.name, file.name()),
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

    /// Only the apps, for tests that are not about anything else.
    fn found_apps(state: &mut LauncherState, query: &str) -> Vec<String> {
        let mut names = found(state, query);
        names.retain(|name| !name.starts_with('['));
        names
    }

    /// Files in Documents, and with a `/` in a folder there. Folders end with one.
    fn files(names: &[&str]) -> Arc<Vec<LocalFile>> {
        let folder = |name: &str| {
            let path = Path::new("C:\\Me").join(name);
            Arc::new(Folder {
                path,
                name: name.to_owned(),
            })
        };
        let file = |name: &&str| {
            let (name, is_folder) = match name.strip_suffix('/') {
                Some(name) => (name, true),
                None => (*name, false),
            };
            let (place, name) = name.rsplit_once('/').unwrap_or(("Documents", name));
            LocalFile::new(folder(place), name.to_owned(), is_folder)
        };
        Arc::new(names.iter().map(file).collect())
    }

    fn fit(query: &str, name: &str, program: &str) -> Option<Score> {
        Query::new(query)?.fit(name, program)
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
        assert_eq!(found_apps(&mut state, "cmd"), ["Command Prompt", "Git CMD"]);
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
        let ca = found_apps(&mut state, "ca");
        assert_eq!(ca[0], "Camera", "pinned");
        assert_eq!(ca[1..4], ["Calendar", "Calculator", "Local Calls"]);
        assert_eq!(ca.iter().filter(|name| *name == "Camera").count(), 1);
        assert_eq!(found(&mut state, "calc"), ["Calculator"]);
        assert_eq!(found_apps(&mut state, "p")[0], "Paint");
        assert!(found(&mut state, "qqq").is_empty());
        let many: Vec<String> = (0..200).map(|i| format!("App {i}")).collect();
        let many: Vec<&str> = many.iter().map(String::as_str).collect();
        assert_eq!(
            found(&mut self::state(&[], &many), "app").len(),
            MAX_RESULTS
        );
    }

    #[test]
    fn settings_and_tools_are_found_by_name_and_by_other_words() {
        let mut state = state(&[], &["Notepad", "Paint"]);
        for (query, name) in [
            ("mobile hotspot", "Mobile hotspot"),
            ("hotspot", "Mobile hotspot"),
            ("tethering", "Mobile hotspot"),
            ("wifi sharing", "Mobile hotspot"),
            ("cast", "Cast"),
            ("miracast", "Cast"),
            ("Wireless Display", "Cast"),
            ("wifi", "Wi-Fi"),
            ("wi-fi", "Wi-Fi"),
            ("bluetooth", "Bluetooth"),
            ("display", "Display"),
            ("resolution", "Display"),
            ("dark mode", "Colors"),
            ("wallpaper", "Background"),
            ("change wallpaper", "Background"),
            ("uninstall", "Installed apps"),
            ("autostart", "Startup apps"),
            ("env", "Environment Variables"),
            ("path variable", "Environment Variables"),
            ("regedit", "Registry Editor"),
            ("devmgmt", "Device Manager"),
            ("drivers", "Device Manager"),
            ("taskmgr", "Task Manager"),
            ("diskmgmt", "Disk Management"),
            ("eventvwr", "Event Viewer"),
            ("screenshot", "Snipping Tool"),
            ("pick color", "Pick color"),
            ("eyedropper", "Pick color"),
            ("color picker", "Pick color"),
            ("gps", "Location"),
            ("bt", "Bluetooth"),
            ("lock", "Lock"),
            ("reboot", "Restart"),
            ("power off", "Shut down"),
            ("log off", "Sign out"),
        ] {
            let found = found(&mut state, query);
            let first = found.first().map(String::as_str);
            assert_eq!(first, Some(&*format!("[{name}]")), "{query}: {found:?}");
        }
        // The other words are not for guesses.
        let is_found = |state: &mut LauncherState, query: &str, name: &str| {
            found(state, query).contains(&format!("[{name}]"))
        };
        assert!(!is_found(&mut state, "ethering", "Mobile hotspot"));
        assert!(!is_found(&mut state, "te", "Mobile hotspot"));
        assert!(is_found(&mut state, "tet", "Mobile hotspot"));
    }

    #[test]
    fn an_app_takes_over_the_words_of_its_entry() {
        let packaged = PinnedApp {
            aumid: Some("Microsoft.ScreenSketch_8wek!App".into()),
            ..app("Snipping Tool", "")
        };
        let mut state = LauncherState::default();
        let editor = app("registry editor", "C:\\Windows\\regedit.exe");
        state.set_apps(&[packaged], Arc::new(vec![editor, app("Paint", "")]));
        assert_eq!(found(&mut state, "screenshot"), ["Snipping Tool"]);
        assert_eq!(found(&mut state, "registry"), ["registry editor"]);
        // An app that fits in both ways is listed once.
        assert_eq!(found(&mut state, "regedit"), ["registry editor"]);
        assert_eq!(found(&mut state, "snipping tool"), ["Snipping Tool"]);
        state.set_apps(&[], Arc::default());
        assert_eq!(found(&mut state, "screenshot"), ["[Snipping Tool]"]);
    }

    /// Makers give their apps short names, and people look for the whole ones.
    #[test]
    fn packaged_apps_are_found_by_the_name_of_their_package() {
        let packaged = |name: &str, aumid: &str| PinnedApp {
            aumid: Some(aumid.to_owned()),
            ..app(name, "")
        };
        let installed = vec![
            packaged(
                "Care Center",
                "AcerInc.AcerCareCenterS_48fr!AcerCare.LightMode",
            ),
            packaged("Quick Access", "AcerInc.QuickAccess_48fr!QuickAccessApp"),
            packaged(
                "Media Player",
                "Microsoft.ZuneMusic_8wek!Microsoft.ZuneMusic",
            ),
            app("Acer Jumpstart", "C:\\Acer\\wall.exe"),
        ];
        let mut state = LauncherState::default();
        state.set_apps(&[], Arc::new(installed));
        for query in [
            "care center",
            "care",
            "acer care",
            "acercare",
            "Acer Care Center",
        ] {
            assert_eq!(found(&mut state, query)[0], "Care Center", "{query}");
        }
        assert_eq!(found(&mut state, "zune"), ["Media Player"]);
        assert_eq!(found(&mut state, "acer quick"), ["Quick Access"]);
        let acer = found_apps(&mut state, "acer");
        assert_eq!(acer, ["Acer Jumpstart", "Care Center"], "names come first");
        // The maker alone would list half of the PC.
        assert!(found(&mut state, "microsoft")
            .iter()
            .all(|name| name != "Media Player"));
        assert!(!found_apps(&mut state, "lightmode").contains(&"Care Center".into()));
    }

    #[test]
    fn a_shortcut_with_an_id_is_still_known_by_its_program() {
        let shortcut = PinnedApp {
            aumid: Some("Hermes.Client.Jumpstart".into()),
            ..app("Acer Jumpstart", "C:\\Acer\\wall.exe")
        };
        assert_eq!(program_of(&shortcut), "wall");
    }

    #[test]
    fn the_shortest_name_wins_and_nobody_is_sent_to_sleep_by_accident() {
        let mut state = state(&[], &["Slack", "Sleep Tracker", "Windows Fax"]);
        assert_eq!(
            found(&mut state, "wi")[0],
            "[Wi-Fi]",
            "closer than Windows Fax"
        );
        let sl = found(&mut state, "sl");
        let sl: Vec<_> = sl.iter().map(String::as_str).collect();
        assert_eq!(sl[..3], ["Slack", "Sleep Tracker", "[Sleep]"]);
        assert_eq!(
            found(&mut state, "sleep")[0],
            "[Sleep]",
            "that is no accident"
        );
        let re = found(&mut state, "re");
        let place = |name: &str| re.iter().position(|found| found == name).unwrap();
        assert!(place("[Restart]") > place("[Registry Editor]"));
        assert!(place("[Restart]") > place("[Resource Monitor]"));
    }

    #[test]
    fn files_have_a_section_of_their_own_below_the_apps() {
        let mut state = state(&[], &["Notepad", "The Sims"]);
        state.set_files(files(&[
            "Thesis/",
            "Thesis/Notes for thesis.docx",
            "notes.txt",
            "Old thesis.pdf",
            "Photo of Theo Simson.png",
        ]));
        assert_eq!(names(&state).len(), 2, "not in the grid");
        state.reset(true);
        state.insert("thesis");
        assert_eq!(
            names(&state),
            [
                "Documents/Thesis",
                "Thesis/Notes for thesis.docx",
                "Documents/Old thesis.pdf",
                "web thesis",
            ],
            "without The Sims, which has these letters by accident"
        );
        let titles = |state: &LauncherState| -> Vec<_> {
            let sections = state.sections();
            sections
                .iter()
                .map(|section| (section.title, section.start, section.len))
                .collect()
        };
        assert_eq!(titles(&state), [("Files & Folders", 0, 3), ("Web", 3, 1)]);
        assert_eq!(state.selected(), Some(0));
        state.reset(true);
        state.insert("no");
        let no = names(&state);
        assert_eq!(no[0], "Notepad");
        let newest = "Thesis/Notes for thesis.docx";
        let first = no.iter().position(|name| name == newest);
        assert_eq!(titles(&state)[0].1, first.unwrap());
        assert_eq!(no.last().unwrap(), "web no");
        state.reset(true);
        state.insert("n");
        let one_letter = names(&state);
        assert!(one_letter.iter().all(|name| !name.contains(".txt")));
        assert!(state.sections().is_empty(), "a single letter says nothing");
        // An extension is a part of the name.
        assert_eq!(found(&mut state, "notes.txt"), ["Documents/notes.txt"]);
        assert_eq!(
            found(&mut state, "thesis pdf"),
            ["Documents/Old thesis.pdf"]
        );
        let sims = found(&mut state, "sims");
        assert_eq!(sims, ["The Sims", "Documents/Photo of Theo Simson.png"]);
        state.set_files(Arc::default());
        assert_eq!(found(&mut state, "thesis"), ["The Sims"]);
    }

    /// The name of a file is long, so a few initials would be in most of them.
    #[test]
    fn a_file_is_found_by_words_and_not_by_initials() {
        let mut state = state(&[], &["Visual Studio Code"]);
        state.set_files(files(&[
            "Cash register for IoT.pdf",
            "Visual Studio Code.pdf",
            "Broadcast.mp4",
            "Plaster cast.jpg",
        ]));
        assert_eq!(
            found(&mut state, "cast"),
            [
                "[Cast]",
                "Documents/Plaster cast.jpg",
                "Documents/Broadcast.mp4",
            ]
        );
        assert_eq!(found(&mut state, "vsc"), ["Visual Studio Code"]);
        // The words may be in any order.
        for query in ["iot cash", "cash iot", "register CASH", "iot pdf"] {
            let cash = ["Documents/Cash register for IoT.pdf"];
            assert_eq!(found(&mut state, query), cash, "{query}");
        }
    }

    #[test]
    fn a_shortcut_on_the_desktop_is_no_second_copy_of_an_app() {
        let mut state = state(&["Brave"], &["Notepad"]);
        state.set_files(files(&[
            "Desktop/Brave.lnk",
            "Desktop/Old Game.url",
            "Desktop/Brave.txt",
            "Notepad.LNK/",
        ]));
        assert_eq!(found(&mut state, "brave"), ["Brave", "Desktop/Brave.txt"]);
        assert_eq!(found(&mut state, "old game"), ["Desktop/Old Game"]);
        let folder = found(&mut state, "notepad");
        assert_eq!(
            folder,
            ["Notepad", "Documents/Notepad.LNK"],
            "it is a folder"
        );
    }

    #[test]
    fn the_newest_of_many_files_come_first() {
        let names: Vec<String> = (0..100).map(|i| format!("Report {i:02}.pdf")).collect();
        let names: Vec<&str> = names.iter().map(String::as_str).collect();
        let mut state = state(&[], &[]);
        state.set_files(files(&names));
        let reports = found(&mut state, "report");
        assert_eq!(reports.len(), MAX_FILES);
        assert_eq!(reports[0], "Documents/Report 00.pdf");
        assert_eq!(reports[1], "Documents/Report 01.pdf");
        // Not the shortest name, but the one that fits best, and then the one from today.
        state.set_files(files(&[
            "Report from Monday.pdf",
            "My report.pdf",
            "Report 1.pdf",
            "Report.pdf",
            "Report/",
            "Report.d/",
        ]));
        assert_eq!(
            found(&mut state, "report"),
            [
                "Documents/Report.pdf",
                "Documents/Report",
                "Documents/Report from Monday.pdf",
                "Documents/Report 1.pdf",
                "Documents/Report.d",
                "Documents/My report.pdf",
            ]
        );
    }

    #[test]
    fn a_file_knows_its_path_and_its_symbol() {
        let symbol = |name: &str| files(&[name])[0].symbol();
        assert_eq!(symbol("Holiday.png/"), Symbol::Folder);
        assert_eq!(symbol("Holiday.PNG"), Symbol::Picture);
        assert_eq!(symbol("Song.flac"), Symbol::Music);
        assert_eq!(symbol("Clip.mp4"), Symbol::Play);
        assert_eq!(symbol("Thesis.docx"), Symbol::File);
        assert_eq!(symbol("README"), Symbol::File);
        assert_eq!(symbol("News.url"), Symbol::Globe);
        let file = &files(&["Desktop/Brave.lnk"])[0];
        assert_eq!(file.path(), Path::new("C:\\Me\\Desktop\\Brave.lnk"));
        assert_eq!(file.name(), "Brave");
        assert_eq!(files(&["ä.lnk"])[0].name(), "ä");
        assert_eq!(files(&[".lnk"])[0].name(), ".lnk");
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
        state.insert("tomorrow");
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
        assert_eq!(names(&state)[..2], ["Word", "Wordpad"]);
        assert_eq!(state.selected(), Some(0));
        state.select(Some(99));
        assert_eq!(state.selected(), None);
    }

    #[test]
    fn new_files_keep_what_is_selected() {
        let mut state = state(&[], &["Reports"]);
        state.set_files(files(&["Report.txt", "Report old.txt"]));
        found(&mut state, "report");
        assert_eq!(names(&state).len(), 3);
        state.select(Some(2));
        state.set_files(files(&["Report new.txt", "Report.txt", "Report old.txt"]));
        let selected = state.item(state.selected().unwrap());
        assert!(matches!(selected, Some(Item::File(file)) if file.name() == "Report old.txt"));
        state.set_files(files(&["Report new.txt"]));
        assert_eq!(state.selected(), Some(0), "it is gone");
        // The same with what is no app and no file.
        found(&mut state, "wifi");
        let index = state.selected();
        state.set_files(files(&["Wifi.txt"]));
        assert_eq!(state.selected(), index);
        assert!(matches!(state.item(0), Some(Item::System(entry)) if entry.name == "Wi-Fi"));
    }
}
