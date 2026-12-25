//! What the launcher shows: a grid of apps, or what fits the typed text.

use std::borrow::Cow;
use std::cmp::Reverse;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use crate::core::app_identity::is_web_app;
use crate::core::events::Key;
use crate::core::symbol::Symbol;
use crate::core::system_catalog::{Action, SystemEntry, CATALOG};
use crate::core::text_field;
use crate::dock_store::{same_key, PinnedApp};

/// Apps beside each other in the grid.
pub const COLUMNS: usize = 6;
/// More characters than any name has.
const MAX_QUERY: usize = 128;
/// Nobody scrolls further than this. They type another letter.
const MAX_RESULTS: usize = 40;
/// Below each title, as long as all groups are shown. Then the next one is not far away.
const MAX_IN_GROUP: usize = 6;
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
    pub fn name(&self) -> &str {
        match self {
            Self::App(app) => &app.display_name,
            Self::System(entry) => entry.name,
            Self::File(file) => file.name(),
            Self::Sum(result) => result,
            Self::Web(query) => query,
        }
    }

    /// What it is, in a word.
    pub fn kind(&self) -> &'static str {
        match self {
            Self::App(_) => "App",
            Self::System(entry) if matches!(entry.action, Action::Page(_)) => "Settings",
            Self::System(_) => "System",
            Self::File(file) if file.is_folder() => "Folder",
            Self::File(_) => "File",
            Self::Sum(_) => "Calculator",
            Self::Web(_) => "Web",
        }
    }

    /// Where it is, or what it does, if that is not clear from its name.
    pub fn summary(&self) -> Cow<'_, str> {
        match self {
            Self::App(app) if is_web_app(&app.id) => "Web app".into(),
            Self::App(app) => app.location().map_or("".into(), |file| way_to(file).into()),
            Self::System(entry) => entry.effect().into(),
            Self::File(file) => (&*file.folder.name).into(),
            Self::Sum(_) | Self::Web(_) => "".into(),
        }
    }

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

/// The folders that lead to a file, as Explorer shows them: `Program Files › Tool`. Of a long
/// way, the middle is left out.
fn way_to(file: &str) -> String {
    const LONGEST: usize = 40;
    let parts = file.split(['\\', '/']).filter(|part| !part.is_empty());
    let mut parts: Vec<&str> = parts.filter(|part| !part.ends_with(':')).collect();
    parts.pop(); // The file itself.
    let Some((first, others)) = parts.split_first() else {
        return String::new();
    };
    let without = |skipped: usize| match skipped {
        0 => parts.join(" › "),
        _ => [&[*first, "…"], &others[skipped..]].concat().join(" › "),
    };
    // The last folder says the most, so it always stays.
    let ways = (0..others.len().max(1)).map(without);
    let mut ways = ways.skip_while(|way| way.chars().count() > LONGEST);
    let shortest = || without(others.len().saturating_sub(1));
    ways.next().unwrap_or_else(shortest)
}

/// What the results are narrowed down to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Filter {
    #[default]
    All,
    Apps,
    /// Also the tools of Windows, and the ways to end the session.
    Settings,
    Files,
}

impl Filter {
    pub fn label(self) -> &'static str {
        match self {
            Self::All => "All",
            Self::Apps => "Apps",
            Self::Settings => "Settings",
            Self::Files => "Files",
        }
    }

    fn includes(self, group: Self) -> bool {
        self == Self::All || self == group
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

impl Entry {
    /// The group that shows it. A sum and the web only belong to all of them together.
    fn group(&self) -> Filter {
        match self {
            Self::Pinned(_) | Self::Installed(_) => Filter::Apps,
            Self::System(_) => Filter::Settings,
            Self::File(_) => Filter::Files,
            Self::Sum(_) | Self::Web => Filter::All,
        }
    }
}

/// What fits, from the best one on.
type Ranked = Vec<(Fit, Entry)>;

/// Takes the best one out of the results. An app or a setting comes before a file, unless it
/// only has the letters somewhere inside of its name, and the name of the file starts with
/// them.
fn take_best(found: &mut Ranked, files: &mut Ranked) -> Option<Entry> {
    let is_file = match (found.first(), files.first()) {
        (Some((own, _)), Some((file, _))) => *own <= Fit::Inside && file > own,
        (own, _) => own.is_none(),
    };
    let from = if is_file { files } else { found };
    (!from.is_empty()).then(|| from.remove(0).1)
}

/// What is below one title.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Section {
    pub title: &'static str,
    pub start: usize,
    pub len: usize,
    /// How many more there are, and the tab that shows them.
    pub more: Option<(usize, Filter)>,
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
    sections: Vec<Section>,
    selected: Option<usize>,
    filter: Filter,
    offers_web: bool,
    finds_files: bool,
}

impl LauncherState {
    pub fn query(&self) -> &str {
        &self.query
    }

    pub fn is_pinned(&self, app: &PinnedApp) -> bool {
        self.pinned.iter().any(|pin| same_key(&pin.id, &app.id))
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

    /// The parts with a title. Every item is in one of them.
    pub fn sections(&self) -> &[Section] {
        &self.sections
    }

    /// Whether this is the result that fits better than all others.
    pub fn is_best_match(&self, index: usize) -> bool {
        !self.is_grid() && index == 0 && self.entries.first() != Some(&Entry::Web)
    }

    pub fn filter(&self) -> Filter {
        self.filter
    }

    /// The tabs above the results.
    pub fn filters(&self) -> &'static [Filter] {
        const ALL: [Filter; 4] = [Filter::All, Filter::Apps, Filter::Settings, Filter::Files];
        // The last one would always be empty for whoever does not want to find files.
        &ALL[..if self.finds_files { 4 } else { 3 }]
    }

    /// Narrows the results down. Returns whether it is another tab.
    pub fn set_filter(&mut self, filter: Filter) -> bool {
        let is_new = !self.is_grid() && filter != self.filter && self.filters().contains(&filter);
        if is_new {
            self.filter = filter;
            self.refresh();
        }
        is_new
    }

    /// Turns to the next tab or to the one before, in a circle.
    pub fn step_filter(&mut self, is_forward: bool) -> bool {
        let filters = self.filters();
        let here = filters.iter().position(|filter| *filter == self.filter);
        let step = if is_forward { 1 } else { filters.len() - 1 };
        self.set_filter(filters[(here.unwrap_or(0) + step) % filters.len()])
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

    pub fn finds_files(&self) -> bool {
        self.finds_files
    }

    /// Whether the user wants to find files at all.
    pub fn set_finds_files(&mut self, finds_files: bool) {
        self.finds_files = finds_files;
        if !self.filters().contains(&self.filter) {
            self.set_filter(Filter::All);
        }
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
            self.filter = Filter::All;
            let pinned = (0..self.pinned.len()).map(Entry::Pinned).collect();
            let installed = (0..self.installed.len()).map(Entry::Installed).collect();
            let groups = [("Pinned", pinned), ("All Apps", installed)];
            self.arrange(groups, usize::MAX);
            self.selected = None;
            return;
        }
        let limit = match self.filter {
            Filter::All => MAX_IN_GROUP,
            _ => MAX_RESULTS,
        };
        self.arrange(self.results(), limit);
        // Enter opens the best result without a further key.
        self.selected = (!self.entries.is_empty()).then_some(0);
    }

    /// Puts the groups below their titles, each with this many items at most.
    fn arrange<const N: usize>(&mut self, groups: [(&'static str, Vec<Entry>); N], limit: usize) {
        self.entries.clear();
        self.sections.clear();
        for (title, group) in groups {
            let Some(first) = group.first() else {
                continue; // Nobody needs the title of nothing.
            };
            let len = group.len().min(limit);
            let more = group.len() - len;
            let more = (more > 0 && self.filter == Filter::All).then_some((more, first.group()));
            self.sections.push(Section {
                title,
                start: self.entries.len(),
                len,
                more,
            });
            self.entries.extend(group.into_iter().take(limit));
        }
    }

    /// What fits the typed text: the best match, and all others by what they are.
    fn results(&self) -> [(&'static str, Vec<Entry>); 5] {
        let filter = self.filter;
        let (mut found, mut files) = match Query::new(&self.query) {
            Some(query) => (self.search(&query), self.search_files(&query)),
            None => Default::default(),
        };
        found.retain(|(_, entry)| filter.includes(entry.group()));
        files.retain(|(_, entry)| filter.includes(entry.group()));
        // Letters that are there by accident only count if nothing really fits.
        let best = found.iter().chain(&files).map(|(fit, _)| *fit).max();
        if best > Some(Fit::Scattered) {
            found.retain(|(fit, _)| *fit > Fit::Scattered);
        }
        let is_all = filter == Filter::All;
        let sum = calculate(self.query.trim()).filter(|_| is_all);
        let sum = sum.map(Entry::Sum);
        let best = sum.or_else(|| take_best(&mut found, &mut files));
        let web = (is_all && self.offers_web).then_some(Entry::Web);

        let found = found.into_iter().map(|(_, entry)| entry);
        let (apps, settings) = found.partition(|entry| entry.group() == Filter::Apps);
        let files = files.into_iter().map(|(_, entry)| entry).collect();
        [
            ("Best match", best.into_iter().collect()),
            ("Apps", apps),
            ("Settings", settings),
            ("Files & Folders", files),
            ("Web", web.into_iter().collect()),
        ]
    }

    /// The apps, each one once, and where they are.
    fn apps(&self) -> impl Iterator<Item = (Entry, &PinnedApp)> {
        let pinned = self.pinned.iter().enumerate();
        let installed = self.installed.iter().enumerate();
        let installed = installed.filter(|(_, app)| !self.is_pinned(app));
        pinned
            .map(|(index, app)| (Entry::Pinned(index), app))
            .chain(installed.map(|(index, app)| (Entry::Installed(index), app)))
    }

    /// The apps, settings and tools that fit, from the best one on.
    fn search(&self, query: &Query) -> Ranked {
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
        let found = found.into_iter();
        found.map(|((fit, _), .., place)| (fit, place)).collect()
    }

    /// The files that fit, from the best one on. Of those that fit equally well, the
    /// newest comes first.
    fn search_files(&self, query: &Query) -> Ranked {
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
        let found = found.into_iter();
        let entry = |(Reverse(fit), index)| (fit, Entry::File(index));
        found.map(entry).collect()
    }

    /// Adds typed or pasted text. Returns whether anything has changed.
    pub fn insert(&mut self, text: &str) -> bool {
        let is_new = text_field::insert(&mut self.query, text, MAX_QUERY);
        self.edited(is_new)
    }

    /// Deletes the last character, or the last word.
    pub fn delete(&mut self, whole_word: bool) -> bool {
        let is_new = text_field::delete(&mut self.query, whole_word);
        self.edited(is_new)
    }

    fn edited(&mut self, is_new: bool) -> bool {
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
            Key::Tab | Key::BackTab | Key::Copy => return false,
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
            display_name: name.to_owned(),
            ..PinnedApp::default()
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
        let mut state = self::state(&[], &many);
        assert_eq!(found_apps(&mut state, "app").len(), 1 + MAX_IN_GROUP);
        state.set_filter(Filter::Apps);
        assert_eq!(state.len(), 1 + MAX_RESULTS);
    }

    /// The title, where it begins and how long it is, for each section.
    fn titles(state: &LauncherState) -> Vec<(&'static str, usize, usize)> {
        let sections = state.sections().iter();
        let sections = sections.map(|section| (section.title, section.start, section.len));
        sections.collect()
    }

    #[test]
    fn results_are_grouped_below_the_one_that_fits_best() {
        let mut state = state(&["Paint"], &["Display Tools", "Displayer", "Notepad"]);
        state.set_files(files(&["Display.pdf", "My display.txt"]));
        state.reset(true);
        state.insert("display");
        assert_eq!(
            names(&state)[..3],
            ["[Display]", "Displayer", "Display Tools"]
        );
        let titles = titles(&state);
        let order: Vec<_> = titles.iter().map(|(title, ..)| *title).collect();
        let settings = state.sections().iter().any(|s| s.title == "Settings");
        let wanted = ["Best match", "Apps", "Settings", "Files & Folders", "Web"];
        let wanted = wanted.into_iter().filter(|t| settings || *t != "Settings");
        assert_eq!(order, wanted.collect::<Vec<_>>());
        // Every result is below exactly one title, and nothing is listed twice.
        let mut next = 0;
        for (_, start, len) in titles {
            assert!(start == next && len > 0);
            next += len;
        }
        assert_eq!(next, state.len());
        let mut all = names(&state);
        let count = all.len();
        all.sort();
        all.dedup();
        assert_eq!(all.len(), count);
        assert!(state.is_best_match(0) && !state.is_best_match(1));
        state.reset(true);
        assert!(!state.is_best_match(0), "the grid has none");
        state.insert("~~");
        assert_eq!(self::titles(&state), [("Web", 0, 1)]);
        assert!(!state.is_best_match(0), "nobody looked for that");
    }

    #[test]
    fn a_file_is_the_best_match_only_if_nothing_else_really_fits() {
        let mut state = state(&[], &["Notepad", "Autoruns"]);
        state.set_files(files(&["Notes.txt", "Runs 2025.xlsx"]));
        assert_eq!(found(&mut state, "note")[0], "Notepad");
        // An app has these letters inside of its name, and the file starts with them.
        let runs = found(&mut state, "runs");
        assert_eq!(runs[..2], ["Documents/Runs 2025.xlsx", "Autoruns"]);
        assert_eq!(found(&mut state, "notes")[0], "Documents/Notes.txt");
    }

    #[test]
    fn a_tab_shows_only_what_belongs_to_it() {
        let mut state = state(&["Color Mixer"], &["Coloring Book"]);
        state.set_files(files(&["Colors.png", "Color/"]));
        state.set_finds_files(true);
        state.reset(true);
        assert!(!state.set_filter(Filter::Apps), "the grid has no tabs");
        state.insert("color");
        let all = state.len();
        let starts = |state: &LauncherState| -> Vec<char> {
            let names = names(state);
            names
                .iter()
                .map(|name| name.chars().next().unwrap())
                .collect()
        };
        assert!(state.set_filter(Filter::Apps));
        assert_eq!(names(&state), ["Color Mixer", "Coloring Book"]);
        assert_eq!(titles(&state), [("Best match", 0, 1), ("Apps", 1, 1)]);
        assert_eq!(state.selected(), Some(0));
        assert!(!state.set_filter(Filter::Apps), "it is open already");
        assert!(state.set_filter(Filter::Settings));
        assert!(!state.is_empty() && starts(&state).iter().all(|c| *c == '['));
        assert!(state.set_filter(Filter::Files));
        assert_eq!(names(&state), ["Documents/Color", "Documents/Colors.png"]);
        // The tab stays while the text gets longer, and what is not there is not shown.
        state.insert("s.");
        assert_eq!(names(&state), ["Documents/Colors.png"]);
        state.insert("~");
        assert!(state.is_empty() && state.sections().is_empty());
        state.reset(true);
        assert_eq!(
            state.filter(),
            Filter::All,
            "a new search begins with everything"
        );
        state.insert("color");
        assert_eq!(state.len(), all);
    }

    #[test]
    fn the_tabs_go_in_a_circle() {
        let mut state = state(&[], &["Paint"]);
        assert!(!state.step_filter(true), "the grid has no tabs");
        state.insert("pa");
        let mut turn = |is_forward| {
            assert!(state.step_filter(is_forward));
            state.filter().label()
        };
        // Whoever does not want to find files has no tab for them.
        assert_eq!(
            [turn(true), turn(true), turn(true)],
            ["Apps", "Settings", "All"]
        );
        assert_eq!([turn(false), turn(false)], ["Settings", "Apps"]);
        state.set_finds_files(true);
        assert_eq!(state.filters().len(), 4);
        assert_eq!(state.filter(), Filter::Apps, "it stays where it is");
        state.set_filter(Filter::Files);
        state.set_finds_files(false);
        assert_eq!(state.filter(), Filter::All);
    }

    #[test]
    fn a_long_group_tells_where_the_rest_is() {
        let names: Vec<String> = (0..20).map(|i| format!("Report {i:02}")).collect();
        let names: Vec<&str> = names.iter().map(String::as_str).collect();
        let mut state = state(&[], &names);
        state.set_finds_files(true);
        state.set_files(files(&["Report.pdf"]));
        state.insert("report");
        let more = |state: &LauncherState| -> Vec<_> {
            let sections = state.sections().iter();
            sections.map(|section| section.more).collect()
        };
        let rest = 20 - 1 - MAX_IN_GROUP;
        assert_eq!(more(&state), [None, Some((rest, Filter::Apps)), None]);
        state.set_filter(Filter::Apps);
        assert_eq!(state.len(), 20);
        assert_eq!(more(&state), [None, None]);
    }

    #[test]
    fn an_item_says_what_it_is_and_where() {
        let of = |item: Item| (item.kind(), item.summary().into_owned());
        let tool = app("Tool", "C:\\Program Files\\Tool\\tool.exe");
        assert_eq!(of(Item::App(&tool)), ("App", "Program Files › Tool".into()));
        let store = PinnedApp {
            aumid: Some("Maker.App_1abc!App".into()),
            ..app("Store", "")
        };
        assert_eq!(of(Item::App(&store)), ("App", "".into()));
        let entry = |name: &str| {
            let entry = CATALOG.iter().find(|entry| entry.name == name).unwrap();
            of(Item::System(entry))
        };
        assert_eq!(entry("Bluetooth"), ("Settings", "".into()));
        assert_eq!(entry("Registry Editor"), ("System", "Windows Tools".into()));
        assert_eq!(entry("Restart"), ("System", "Closes all apps".into()));
        assert_eq!(entry("Lock"), ("System", "Your apps stay open".into()));
        let files = files(&["Thesis/", "Thesis/Notes.txt"]);
        assert_eq!(of(Item::File(&files[0])), ("Folder", "Documents".into()));
        assert_eq!(of(Item::File(&files[1])), ("File", "Thesis".into()));
        assert_eq!(of(Item::Sum("42")), ("Calculator", "".into()));
        assert_eq!(of(Item::Web("42")), ("Web", "".into()));
    }

    #[test]
    fn a_long_way_to_a_file_is_told_by_its_ends() {
        let tests = [
            ("C:\\Program Files\\Tool\\tool.exe", "Program Files › Tool"),
            ("C:\\tool.exe", ""),
            ("", ""),
            ("tool.exe", ""),
            (
                "C:\\Program Files\\Microsoft Office\\root\\Office16\\WINWORD.EXE",
                "Program Files › … › root › Office16",
            ),
            (
                "C:\\Me\\One folder with a rather long name\\Another one with a long name\\a.exe",
                "Me › … › Another one with a long name",
            ),
        ];
        for (file, way) in tests {
            assert_eq!(way_to(file), way, "{file}");
        }
        let lonely = format!("C:\\{}\\a.exe", "x".repeat(80));
        assert_eq!(
            way_to(&lonely),
            "x".repeat(80),
            "there is nothing to leave out"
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
        found(&mut state, "re");
        state.set_filter(Filter::Settings);
        let re = names(&state);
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
        let (best, others) = (("Best match", 0, 1), ("Files & Folders", 1, 2));
        assert_eq!(titles(&state), [best, others, ("Web", 3, 1)]);
        assert_eq!(state.selected(), Some(0));
        state.reset(true);
        state.insert("no");
        let no = names(&state);
        assert_eq!(no[0], "Notepad");
        let newest = "Thesis/Notes for thesis.docx";
        let first = no.iter().position(|name| name == newest);
        let is_files = |(title, ..): &&(&str, usize, usize)| *title == "Files & Folders";
        let titles = titles(&state);
        assert_eq!(titles.iter().find(is_files).unwrap().1, first.unwrap());
        assert_eq!(no.last().unwrap(), "web no");
        state.reset(true);
        state.insert("n");
        let one_letter = names(&state);
        let is_file = |name: &String| name.contains('/');
        assert!(
            !one_letter.iter().any(is_file),
            "a single letter says nothing"
        );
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
        assert_eq!(reports.len(), 1 + MAX_IN_GROUP);
        assert_eq!(reports[0], "Documents/Report 00.pdf");
        assert_eq!(reports[1], "Documents/Report 01.pdf");
        state.set_finds_files(true);
        state.set_filter(Filter::Files);
        assert_eq!(state.len(), 1 + MAX_RESULTS);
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
        assert_eq!(
            state.sections().len(),
            3,
            "the arrows do not stop at titles"
        );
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
