//! Emoji, kaomoji and symbols, with the words that find them.
//!
//! They are a part of the program, so nothing is ever asked from the internet. Each file
//! has one item in a line, a tab, and its words in English and in Indonesian. A line that
//! begins with `#` is the name of a section.

/// A picture, a face or a sign.
pub type Item = &'static str;

/// The name of a section, and what belongs to it.
pub type Section = (&'static str, Vec<Item>);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Catalog {
    Emoji,
    Kaomoji,
    Symbols,
}

impl Catalog {
    pub const ALL: [Self; 3] = [Self::Emoji, Self::Kaomoji, Self::Symbols];

    fn text(self) -> &'static str {
        match self {
            Self::Emoji => include_str!("input_catalog/emoji.txt"),
            Self::Kaomoji => include_str!("input_catalog/kaomoji.txt"),
            Self::Symbols => include_str!("input_catalog/symbols.txt"),
        }
    }

    /// Every item with its words, one after another.
    fn items(self) -> impl Iterator<Item = (Item, &'static str)> {
        self.text().lines().filter_map(|line| line.split_once('\t'))
    }

    pub fn sections(self) -> Vec<Section> {
        let mut sections: Vec<Section> = Vec::new();
        for line in self.text().lines() {
            if let Some(name) = line.strip_prefix("# ") {
                sections.push((name, Vec::new()));
            } else if let (Some((_, items)), Some((item, _))) =
                (sections.last_mut(), line.split_once('\t'))
            {
                items.push(item);
            }
        }
        sections
    }

    /// The items that fit to every typed word, from the best one on. A word fits if it
    /// begins like that.
    pub fn search(self, query: &str) -> Vec<Item> {
        let query = query.to_lowercase();
        let typed: Vec<&str> = query.split_whitespace().collect();
        let mut found: Vec<_> = self
            .items()
            .filter_map(|(item, words)| Some((score(&typed, words)?, item)))
            .collect();
        // Those that fit alike stay in the order of the catalog.
        found.sort_by_key(|(score, _)| *score);
        found.into_iter().map(|(_, item)| item).collect()
    }

    /// How many of them are remembered: two rows.
    fn most_recent(self) -> usize {
        match self {
            Self::Emoji | Self::Symbols => 16,
            Self::Kaomoji => 4,
        }
    }
}

/// How well the words of an item fit: smaller is better. `None` if a typed word is missing.
fn score(typed: &[&str], words: &str) -> Option<usize> {
    /// What only begins like the typed word comes after everything that is that word.
    const UNFINISHED: usize = 100;
    let one = |start: &&str| {
        let words = words.split(' ').enumerate();
        // The first words say best what it is.
        let fitting = words.filter(|(_, word)| word.starts_with(*start));
        fitting
            .map(|(place, word)| place + if word == *start { 0 } else { UNFINISHED })
            .min()
    };
    typed.iter().map(one).sum()
}

/// What was chosen last, from the newest on. It is forgotten when the dock ends.
#[derive(Debug, Default)]
pub struct Recent([Vec<Item>; Catalog::ALL.len()]);

impl Recent {
    pub fn of(&self, catalog: Catalog) -> &[Item] {
        &self.0[catalog as usize]
    }

    pub fn remember(&mut self, catalog: Catalog, item: Item) {
        let items = &mut self.0[catalog as usize];
        items.retain(|known| *known != item);
        items.insert(0, item);
        items.truncate(catalog.most_recent());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn every_line_has_an_item_and_its_words() {
        for catalog in Catalog::ALL {
            let mut known = HashSet::new();
            for line in catalog.text().lines() {
                if line.starts_with("# ") {
                    continue;
                }
                let (item, words) = line.split_once('\t').expect(line);
                assert!(!item.trim().is_empty() && item.trim() == item, "{line}");
                assert!(known.insert(item), "{item} is there twice");
                let is_plain = |word: &str| {
                    !word.is_empty() && word.bytes().all(|byte| byte.is_ascii_lowercase())
                };
                assert!(words.split(' ').all(is_plain), "{line}");
            }
            let all: usize = catalog
                .sections()
                .iter()
                .map(|(_, items)| items.len())
                .sum();
            assert_eq!(all, known.len(), "each one is in a section");
        }
    }

    #[test]
    fn the_catalogs_are_as_large_as_they_have_to_be() {
        let names = |catalog: Catalog| -> Vec<_> {
            let sections = catalog.sections();
            assert!(sections.iter().all(|(_, items)| items.len() >= 6));
            sections.into_iter().map(|(name, _)| name).collect()
        };
        assert_eq!(
            names(Catalog::Emoji),
            ["Smileys", "Hands", "Nature", "Food", "Objects", "Symbols"]
        );
        assert_eq!(names(Catalog::Kaomoji)[..2], ["Happy", "Love"]);
        assert_eq!(names(Catalog::Symbols)[..3], ["Arrows", "Math", "Money"]);
        for (catalog, least) in [
            (Catalog::Emoji, 500),
            (Catalog::Kaomoji, 60),
            (Catalog::Symbols, 120),
        ] {
            assert!(catalog.items().count() >= least, "{catalog:?}");
        }
    }

    #[test]
    fn what_was_asked_for_is_there() {
        let has = |catalog: Catalog, item: &str| catalog.items().any(|(known, _)| known == item);
        for face in ["¯\\_(ツ)_/¯", "(╯°□°）╯︵ ┻━┻", "(づ｡◕‿‿◕｡)づ", "ʕ•ᴥ•ʔ"]
        {
            assert!(has(Catalog::Kaomoji, face), "{face}");
        }
        for symbol in "→ ← ↑ ↓ ± ° © ® ™ ✓ ✕ ≠ ≤ ≥ × ÷ Rp $ € £ ¥ § • — … α β π Ω Δ".split(' ')
        {
            assert!(has(Catalog::Symbols, symbol), "{symbol}");
        }
    }

    #[test]
    fn words_find_emoji_in_both_languages() {
        let first = |query: &str| Catalog::Emoji.search(query)[0];
        for (query, expected) in [
            ("fire", "🔥"),
            ("api", "🔥"),
            ("jempol", "👍"),
            ("thumbs up", "👍"),
            ("kopi", "☕"),
            ("musik", "🎵"),
            ("HATI", "❤️"),
            ("hati patah", "💔"),
            ("Senyum", "😀"),
            ("ketawa", "😆"),
            ("terima kasih", "🙏"),
        ] {
            assert_eq!(first(query), expected, "{query}");
        }
        let laughing = Catalog::Emoji.search("ketawa");
        assert!(laughing.contains(&"🤣") && laughing.contains(&"😂"));
        assert_eq!(Catalog::Symbols.search("rupiah"), ["Rp"]);
        assert_eq!(Catalog::Symbols.search("panah kanan")[0], "→");
        assert_eq!(Catalog::Kaomoji.search("shrug"), ["¯\\_(ツ)_/¯"]);
    }

    #[test]
    fn the_beginning_of_a_word_is_enough() {
        let some = Catalog::Emoji.search("ketaw");
        assert!(some.contains(&"😂"));
        // A whole word comes first: a cat, and not something with a catch.
        let cats = Catalog::Emoji.search("cat");
        assert!(cats[0] == "😺" && cats.contains(&"🐱"));
        assert!(Catalog::Emoji.search("etawa").is_empty(), "but not its end");
        assert!(
            Catalog::Emoji.search("kopi xyz").is_empty(),
            "each word counts"
        );
        // Without a word, all of them fit.
        let all = Catalog::Emoji.items().count();
        assert_eq!(Catalog::Emoji.search("  ").len(), all);
    }

    #[test]
    fn the_newest_choice_comes_first_and_only_once() {
        let mut recent = Recent::default();
        assert!(recent.of(Catalog::Emoji).is_empty());
        for item in ["🔥", "👍", "🔥"] {
            recent.remember(Catalog::Emoji, item);
        }
        assert_eq!(recent.of(Catalog::Emoji), ["🔥", "👍"]);
        assert!(recent.of(Catalog::Kaomoji).is_empty(), "each has its own");
        for (item, _) in Catalog::Emoji.items().take(40) {
            recent.remember(Catalog::Emoji, item);
        }
        assert_eq!(recent.of(Catalog::Emoji).len(), 16);
        for (item, _) in Catalog::Kaomoji.items() {
            recent.remember(Catalog::Kaomoji, item);
        }
        assert_eq!(recent.of(Catalog::Kaomoji).len(), 4);
    }
}
