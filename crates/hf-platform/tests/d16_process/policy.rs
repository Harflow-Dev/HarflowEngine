//! Pure, deliberately narrow grants for disposable D16 custody.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Role {
    Owner,
    Writer,
    Fake,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Observation {
    Matching,
    Exited,
    Dead,
    Mismatch,
    Unknown,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Action {
    Term,
    Kill,
}
#[derive(Debug)]
pub struct Policy {
    sealed: bool,
    observations: [Observation; 3],
    used: [[bool; 2]; 3],
}
impl Role {
    pub fn index(self) -> usize {
        match self {
            Self::Owner => 0,
            Self::Writer => 1,
            Self::Fake => 2,
        }
    }
}
impl Default for Policy {
    fn default() -> Self {
        Self::new()
    }
}
impl Policy {
    pub fn new() -> Self {
        Self {
            sealed: false,
            observations: [Observation::Unknown; 3],
            used: [[false; 2]; 3],
        }
    }
    pub fn seal(&mut self) -> Result<(), &'static str> {
        if self.sealed {
            return Err("reseal");
        }
        self.sealed = true;
        Ok(())
    }
    pub fn record(&mut self, role: Role, value: Observation) {
        self.observations[role.index()] = value;
    }
    pub fn authorize(
        &mut self,
        role: Role,
        action: Action,
        helpers_clear: bool,
    ) -> Result<(), &'static str> {
        let gone = |r: Role| {
            matches!(
                self.observations[r.index()],
                Observation::Exited | Observation::Dead | Observation::Mismatch
            )
        };
        if !self.sealed || role == Role::Fake || !gone(Role::Fake) {
            return Err("ungranted");
        }
        if role == Role::Owner && (!gone(Role::Writer) || !helpers_clear) {
            return Err("waiter-order");
        }
        if role == Role::Writer && self.observations[Role::Owner.index()] != Observation::Matching {
            return Err("original-waiter-not-matching");
        }
        if self.observations[role.index()] != Observation::Matching {
            return Err("not-matching");
        }
        let index = if action == Action::Term { 0 } else { 1 };
        if self.used[role.index()][index] || (index == 1 && !self.used[role.index()][0]) {
            return Err("signal-order");
        }
        self.used[role.index()][index] = true;
        self.observations[role.index()] = Observation::Unknown;
        if role == Role::Writer {
            self.observations[Role::Owner.index()] = Observation::Unknown;
        }
        Ok(())
    }
}
