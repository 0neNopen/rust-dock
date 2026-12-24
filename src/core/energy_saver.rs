//! Switches Energy Saver on and off, and always gives back what belongs to the user.
//!
//! Windows has no switch for it that a program may use. But it begins to save when the
//! charge is not above a threshold of the power plan, which is the slider in the settings of
//! Windows. With a threshold of 100 %, it saves at any charge. The user's own thresholds
//! are kept until then, also if the PC restarts meanwhile.

/// The charge below which Windows begins to save, in percent: while plugged in, and on
/// battery. 0 is never.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Thresholds {
    pub ac: u32,
    pub dc: u32,
}

impl Thresholds {
    pub const ALWAYS: Self = Self { ac: 100, dc: 100 };
    pub const NEVER: Self = Self { ac: 0, dc: 0 };
    /// For somebody whose own ones are not known.
    const USUAL: Self = Self { ac: 0, dc: 20 };

    /// Whether Windows saves with this charge.
    fn include(self, supply: Charge) -> bool {
        let threshold = if supply.plugged_in { self.ac } else { self.dc };
        u32::from(supply.percent) <= threshold
    }
}

/// How full the battery is, and whether it is in use.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Charge {
    pub percent: u8,
    pub plugged_in: bool,
}

/// What the dock has changed, and what it has to give back.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Loan {
    /// The power plan that it is about.
    pub plan: String,
    /// The user's thresholds.
    pub own: Thresholds,
    /// Those of the dock.
    pub set: Thresholds,
}

impl Loan {
    pub fn to_text(&self) -> String {
        let Self { plan, own, set } = self;
        format!(
            "# Energy Saver was switched in rust-dock. These are your own thresholds, which\n\
             # come back when it is switched off.\n\
             plan = \"{plan}\"\n\
             own_ac = {}\nown_dc = {}\nset_ac = {}\nset_dc = {}\n",
            own.ac, own.dc, set.ac, set.dc
        )
    }

    /// `None` if this is something else.
    pub fn parse(text: &str) -> Option<Self> {
        let table: toml::Table = text.parse().ok()?;
        let percent = |key: &str| {
            let value = table.get(key)?.as_integer()?;
            u32::try_from(value).ok().filter(|value| *value <= 100)
        };
        Some(Self {
            plan: table.get("plan")?.as_str()?.to_owned(),
            own: Thresholds {
                ac: percent("own_ac")?,
                dc: percent("own_dc")?,
            },
            set: Thresholds {
                ac: percent("set_ac")?,
                dc: percent("set_dc")?,
            },
        })
    }
}

/// Why Energy Saver is not as the user wants it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refusal {
    /// Windows starts it only on battery.
    PluggedIn,
    /// Something else, such as a policy of the company, decides about it.
    Windows,
}

/// The part of Windows that the switch works with.
pub trait PowerPlans {
    /// The plan that is in use.
    fn active(&self) -> Option<String>;
    fn read(&self, plan: &str) -> Option<Thresholds>;
    /// Returns whether Windows has taken them. It looks at the ones of the active plan at
    /// once.
    fn write(&mut self, plan: &str, thresholds: Thresholds) -> bool;
    /// Whether Energy Saver is as it should be, after a moment at most.
    fn becomes(&mut self, is_saving: bool) -> bool;
    /// `None` on a PC without a battery.
    fn charge(&self) -> Option<Charge>;
    fn loan(&self) -> Option<Loan>;
    /// Remembers it, or forgets the last one.
    fn set_loan(&mut self, loan: Option<Loan>);
}

/// The user's own thresholds of a plan. What the dock has set does not count, and neither
/// does an old 100 % whose origin nobody knows.
fn own(present: Thresholds, loan: Option<&Loan>) -> Thresholds {
    let own = |present: u32, borrowed: Option<(u32, u32)>, usual: u32| match borrowed {
        Some((own, set)) if set == present => own,
        _ if present >= 100 => usual,
        _ => present,
    };
    Thresholds {
        ac: own(
            present.ac,
            loan.map(|loan| (loan.own.ac, loan.set.ac)),
            Thresholds::USUAL.ac,
        ),
        dc: own(
            present.dc,
            loan.map(|loan| (loan.own.dc, loan.set.dc)),
            Thresholds::USUAL.dc,
        ),
    }
}

/// Gives back what the dock has borrowed from a plan.
fn give_back(plans: &mut impl PowerPlans, loan: &Loan) {
    if let Some(present) = plans.read(&loan.plan) {
        plans.write(&loan.plan, own(present, Some(loan)));
    }
    plans.set_loan(None);
}

/// Switches Energy Saver on or off. If Windows does not follow, everything is as before.
pub fn switch(plans: &mut impl PowerPlans, on: bool) -> Result<(), Refusal> {
    let plan = plans.active().ok_or(Refusal::Windows)?;
    let present = plans.read(&plan).ok_or(Refusal::Windows)?;
    let loan = plans.loan();
    if let Some(other) = loan.as_ref().filter(|loan| loan.plan != plan) {
        give_back(plans, other); // The user has chosen another plan since.
    }
    let own = own(present, loan.as_ref().filter(|loan| loan.plan == plan));
    let charge = plans.charge();
    let is_due = |thresholds: Thresholds| charge.is_some_and(|now| thresholds.include(now));

    if !on && !is_due(own) {
        plans.write(&plan, own);
        plans.set_loan(None);
        if plans.becomes(false) {
            return Ok(());
        }
    }
    // Below the user's own threshold, Windows only stops if there is none at all.
    let set = if on {
        Thresholds::ALWAYS
    } else {
        Thresholds::NEVER
    };
    // First of all, because the dock may end at any time.
    plans.set_loan(Some(Loan {
        plan: plan.clone(),
        own,
        set,
    }));
    if present == set {
        // Windows only looks again if something changes.
        plans.write(&plan, own);
    }
    if plans.write(&plan, set) && plans.becomes(on) {
        return Ok(());
    }
    plans.write(&plan, own);
    plans.set_loan(None);
    Err(match charge {
        Some(now) if on && now.plugged_in => Refusal::PluggedIn,
        _ => Refusal::Windows,
    })
}

/// While the PC is plugged in and Windows does not save, nobody needs what was borrowed. So
/// what the user switches lasts until the battery is charged, and not forever.
pub fn settle(plans: &mut impl PowerPlans, is_saving: bool) {
    let is_plugged_in = plans.charge().is_none_or(|now| now.plugged_in);
    if let Some(loan) = plans.loan().filter(|_| is_plugged_in && !is_saving) {
        give_back(plans, &loan);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    /// Windows as it works on a laptop.
    struct Laptop {
        active: &'static str,
        plans: HashMap<String, Thresholds>,
        charge: Charge,
        /// Whether it can save while it is plugged in.
        saves_on_ac: bool,
        /// A policy: the values can be written, but nothing comes of them.
        is_managed: bool,
        /// Nothing can be written.
        is_locked: bool,
        loan: Option<Loan>,
        is_saving: bool,
        writes: usize,
    }

    impl Laptop {
        fn on_battery(percent: u8) -> Self {
            let mut laptop = Self {
                active: "balanced",
                plans: HashMap::from([
                    ("balanced".to_owned(), Thresholds { ac: 0, dc: 30 }),
                    ("quiet".to_owned(), Thresholds { ac: 5, dc: 45 }),
                ]),
                charge: Charge {
                    percent,
                    plugged_in: false,
                },
                saves_on_ac: false,
                is_managed: false,
                is_locked: false,
                loan: None,
                is_saving: false,
                writes: 0,
            };
            laptop.look();
            laptop
        }

        /// Windows looks at the charge.
        fn look(&mut self) {
            let can_save = !self.charge.plugged_in || self.saves_on_ac;
            self.is_saving = can_save && self.plans[self.active].include(self.charge);
        }

        fn plug(&mut self, plugged_in: bool) {
            self.charge.plugged_in = plugged_in;
            self.look();
        }

        fn thresholds(&self) -> (u32, u32) {
            let Thresholds { ac, dc } = self.plans[self.active];
            (ac, dc)
        }
    }

    impl PowerPlans for Laptop {
        fn active(&self) -> Option<String> {
            Some(self.active.to_owned())
        }
        fn read(&self, plan: &str) -> Option<Thresholds> {
            self.plans.get(plan).copied()
        }
        fn write(&mut self, plan: &str, thresholds: Thresholds) -> bool {
            self.writes += 1;
            if self.is_locked {
                return false;
            }
            let is_new = self.plans.insert(plan.to_owned(), thresholds) != Some(thresholds);
            if is_new && plan == self.active && !self.is_managed {
                self.look();
            }
            true
        }
        fn becomes(&mut self, is_saving: bool) -> bool {
            self.is_saving == is_saving
        }
        fn charge(&self) -> Option<Charge> {
            Some(self.charge)
        }
        fn loan(&self) -> Option<Loan> {
            self.loan.clone()
        }
        fn set_loan(&mut self, loan: Option<Loan>) {
            self.loan = loan;
        }
    }

    #[test]
    fn the_own_thresholds_come_back() {
        let mut laptop = Laptop::on_battery(60);
        assert_eq!(switch(&mut laptop, true), Ok(()));
        assert!(laptop.is_saving);
        assert_eq!(laptop.thresholds(), (100, 100));
        // The PC restarts. Only the file is left.
        let text = laptop.loan.take().unwrap().to_text();
        laptop.loan = Loan::parse(&text);
        assert_eq!(switch(&mut laptop, false), Ok(()));
        assert!(!laptop.is_saving);
        assert_eq!(laptop.thresholds(), (0, 30));
        assert_eq!(laptop.loan, None);
    }

    /// The switch was used twice before Windows was asked again.
    #[test]
    fn a_second_time_does_not_take_100_for_the_own_one() {
        let mut laptop = Laptop::on_battery(60);
        switch(&mut laptop, true).unwrap();
        switch(&mut laptop, true).unwrap();
        assert_eq!(laptop.loan.as_ref().unwrap().own.dc, 30);
        switch(&mut laptop, false).unwrap();
        assert_eq!(laptop.thresholds(), (0, 30));
    }

    #[test]
    fn without_a_memory_100_becomes_the_usual_20() {
        let mut laptop = Laptop::on_battery(60);
        laptop.plans.insert("balanced".into(), Thresholds::ALWAYS);
        laptop.look();
        assert!(laptop.is_saving);
        assert_eq!(switch(&mut laptop, false), Ok(()));
        assert_eq!(laptop.thresholds(), (0, 20));
        assert!(!laptop.is_saving);
    }

    #[test]
    fn a_threshold_that_the_user_has_changed_since_is_their_own() {
        let mut laptop = Laptop::on_battery(60);
        switch(&mut laptop, true).unwrap();
        let mine = Thresholds { ac: 100, dc: 40 };
        laptop.write("balanced", mine);
        assert!(!laptop.is_saving, "60 is more than 40");
        switch(&mut laptop, true).unwrap();
        assert_eq!(
            laptop.loan.as_ref().unwrap().own,
            Thresholds { ac: 0, dc: 40 }
        );
        switch(&mut laptop, false).unwrap();
        assert_eq!(laptop.thresholds(), (0, 40));
    }

    /// Windows has begun on its own, because the battery is nearly empty.
    #[test]
    fn off_means_off_also_below_the_own_threshold() {
        let mut laptop = Laptop::on_battery(18);
        assert!(laptop.is_saving);
        assert_eq!(switch(&mut laptop, false), Ok(()));
        assert!(!laptop.is_saving);
        assert_eq!(laptop.thresholds(), (0, 0));
        // It lasts until the PC is plugged in.
        settle(&mut laptop, false);
        assert_eq!(laptop.thresholds(), (0, 0), "still on battery");
        laptop.plug(true);
        settle(&mut laptop, false);
        assert_eq!((laptop.thresholds(), &laptop.loan), ((0, 30), &None));
        laptop.plug(false);
        assert!(laptop.is_saving, "Windows decides again");
    }

    #[test]
    fn on_again_after_that_keeps_the_same_own_thresholds() {
        let mut laptop = Laptop::on_battery(18);
        switch(&mut laptop, false).unwrap();
        assert_eq!(switch(&mut laptop, true), Ok(()));
        assert!(laptop.is_saving);
        assert_eq!(
            laptop.loan.as_ref().unwrap().own,
            Thresholds { ac: 0, dc: 30 }
        );
        laptop.charge.percent = 80;
        laptop.look();
        switch(&mut laptop, false).unwrap();
        assert_eq!(laptop.thresholds(), (0, 30));
    }

    #[test]
    fn what_windows_refuses_leaves_nothing_behind() {
        let mut laptop = Laptop::on_battery(60);
        laptop.plug(true);
        assert_eq!(switch(&mut laptop, true), Err(Refusal::PluggedIn));
        assert_eq!((laptop.thresholds(), &laptop.loan), ((0, 30), &None));
        for change in [
            (|laptop| laptop.is_managed = true) as fn(&mut Laptop),
            |laptop| laptop.is_locked = true,
        ] {
            let mut laptop = Laptop::on_battery(60);
            change(&mut laptop);
            assert_eq!(switch(&mut laptop, true), Err(Refusal::Windows));
            assert_eq!((laptop.thresholds(), &laptop.loan), ((0, 30), &None));
        }
        // Energy Saver that cannot be ended.
        let mut laptop = Laptop::on_battery(18);
        laptop.is_managed = true;
        assert_eq!(switch(&mut laptop, false), Err(Refusal::Windows));
        assert_eq!((laptop.thresholds(), &laptop.loan), ((0, 30), &None));
    }

    /// Newer versions of Windows may save while they are plugged in.
    #[test]
    fn it_works_on_the_charger_where_windows_lets_it() {
        let mut laptop = Laptop::on_battery(60);
        laptop.saves_on_ac = true;
        laptop.plug(true);
        assert_eq!(switch(&mut laptop, true), Ok(()));
        assert!(laptop.is_saving);
        settle(&mut laptop, true);
        assert_eq!(laptop.thresholds(), (100, 100), "it is still in use");
        assert_eq!(switch(&mut laptop, false), Ok(()));
        assert_eq!(laptop.thresholds(), (0, 30));
    }

    #[test]
    fn what_was_switched_on_lasts_until_the_battery_is_charged() {
        let mut laptop = Laptop::on_battery(60);
        switch(&mut laptop, true).unwrap();
        laptop.plug(true);
        assert!(!laptop.is_saving);
        settle(&mut laptop, false);
        assert_eq!((laptop.thresholds(), &laptop.loan), ((0, 30), &None));
        // Without a loan, nothing is touched.
        let writes = laptop.writes;
        settle(&mut laptop, false);
        assert_eq!(laptop.writes, writes);
    }

    #[test]
    fn another_plan_gets_its_own_thresholds_back_as_well() {
        for on in [true, false] {
            let mut laptop = Laptop::on_battery(60);
            switch(&mut laptop, true).unwrap();
            laptop.active = "quiet";
            laptop.look();
            assert_eq!(switch(&mut laptop, on), Ok(()));
            assert_eq!(laptop.is_saving, on);
            assert_eq!(laptop.plans["balanced"], Thresholds { ac: 0, dc: 30 });
            switch(&mut laptop, false).unwrap();
            assert_eq!(laptop.plans["quiet"], Thresholds { ac: 5, dc: 45 });
            assert_eq!(laptop.loan, None);
        }
    }

    #[test]
    fn only_a_complete_loan_is_read() {
        let loan = Loan {
            plan: "f03c0c4c-b990-4f64-9a8e-10db3224cc05".into(),
            own: Thresholds { ac: 0, dc: 30 },
            set: Thresholds::ALWAYS,
        };
        let text = loan.to_text();
        assert_eq!(Loan::parse(&text), Some(loan));
        for broken in [
            String::new(),
            "own_dc = 30".into(),
            text.replace("own_dc = 30", "own_dc = 300"),
            text.replace("own_dc = 30", "own_dc = -1"),
            text.replace("own_dc = 30", "own_dc = \"30\""),
            text.replace("plan", "plans"),
            text.replace('"', ""),
        ] {
            assert_eq!(Loan::parse(&broken), None, "{broken}");
        }
    }
}
