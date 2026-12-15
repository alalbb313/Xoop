use crate::{
    config::{Binding, Config},
    layout::{Action, CYCLES},
    platform::Input,
};

#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Choice {
    pub slot: Option<usize>,
    pub action: Option<Action>,
    pub index: usize,
}

impl Choice {
    pub fn pointer(&mut self, slot: Option<usize>, advance: bool, reverse: bool, cfg: &Config) {
        if let Some(i) = slot {
            self.select(Some(i), cfg.cycle(i), advance, reverse);
        } else {
            *self = Self::default();
        }
    }
    pub(crate) fn select(
        &mut self,
        slot: Option<usize>,
        cycle: &[Action],
        advance: bool,
        reverse: bool,
    ) {
        if cycle.is_empty() {
            return;
        }
        let same = slot == self.slot && self.action == cycle.get(self.index).copied();
        let delta = if reverse { cycle.len() - 1 } else { 1 };
        let index = if !same {
            0
        } else if advance {
            (self.index + delta) % cycle.len()
        } else {
            self.index
        };
        *self = Self {
            slot,
            action: Some(cycle[index]),
            index,
        };
    }
    pub fn keyboard(&mut self, action: Action, reverse: bool) {
        let slot = CYCLES.iter().position(|c| c.contains(&action));
        let cycle = match slot {
            Some(i @ (0 | 2 | 4 | 6)) if CYCLES[i][0] == action => CYCLES[i],
            _ => std::slice::from_ref(&action),
        };
        self.keyboard_cycle(slot, cycle, reverse);
    }
    fn keyboard_cycle(&mut self, slot: Option<usize>, cycle: &[Action], reverse: bool) {
        // A second binding may include the current action at a different
        // position. Loop continues from that action, even across bindings.
        // Preserve the exact index for duplicate custom entries.
        let same = slot == self.slot && self.action == cycle.get(self.index).copied();
        if !same && let Some(position) = cycle.iter().position(|a| Some(*a) == self.action) {
            self.slot = slot;
            self.index = position;
        }
        self.select(slot, cycle, true, reverse);
    }
    pub fn binding(&mut self, binding: &Binding, cfg: &Config, reverse: bool) {
        let slot = CYCLES.iter().position(|c| c.contains(&binding.action));
        let reverse = reverse
            && !cfg.trigger.split('+').any(|key| key.ends_with("-shift"))
            && !binding.key.split('+').any(|key| key == "shift");
        if let Some(cycle) = &binding.cycle {
            self.keyboard_cycle(slot, cycle, reverse);
        } else if binding.action == Action::Cycle {
            self.keyboard_cycle(None, &cfg.custom_cycle, reverse);
        } else if legacy_bindings(cfg) {
            self.keyboard(binding.action, reverse);
        } else {
            self.select(slot, std::slice::from_ref(&binding.action), true, reverse);
        }
    }

    pub fn key_press(&mut self, keys: &[String], new: &str, cfg: &Config, reverse: bool) -> bool {
        if let Some(binding) = cfg.binding_for(keys) {
            if binding.cycle.as_ref().is_some_and(Vec::is_empty) {
                return false;
            }
            self.binding(binding, cfg, reverse);
            true
        } else if let Some(action) = key_action(keys, new, cfg) {
            self.keyboard(action, reverse);
            true
        } else {
            false
        }
    }
}

pub(crate) fn legacy_bindings(cfg: &Config) -> bool {
    cfg.bindings
        .iter()
        .filter(|b| !b.bypass_trigger_key)
        .all(|b| b.cycle.is_none() && !b.key.contains('+'))
}

pub fn key_action(keys: &[String], new: &str, cfg: &Config) -> Option<Action> {
    use Action::*;
    if let Some(binding) = cfg.binding_for(keys) {
        return Some(binding.action);
    }
    // Before profiles stored chords and cycles, two directional keys
    // implicitly selected the corresponding corner.
    if keys.len() != 2 || !legacy_bindings(cfg) {
        return None;
    }
    let lookup = |k: &str| {
        cfg.bindings
            .iter()
            .find(|b| !k.is_empty() && b.key == k)
            .map(|b| b.action)
    };
    let primary = lookup(new)?;
    for other in keys.iter().filter_map(|k| lookup(k)) {
        match (primary, other) {
            (Top, Right) | (Right, Top) => return Some(NE),
            (Bottom, Right) | (Right, Bottom) => return Some(SE),
            (Top, Left) | (Left, Top) => return Some(NW),
            (Bottom, Left) | (Left, Bottom) => return Some(SW),
            _ => {}
        }
    }
    Some(primary)
}

/// Only transitions advance cycles. A held key or movement within a sector
/// must not accidentally step through several sizes at the polling rate.
pub struct Gesture {
    pub anchor: (f32, f32),
    pub choice: Choice,
    previous: Input,
}
impl Gesture {
    pub fn new(start: &Input) -> Self {
        Self {
            anchor: (start.x, start.y),
            choice: Choice::default(),
            previous: Input {
                x: start.x,
                y: start.y,
                left: start.left,
                ..Default::default()
            },
        }
    }
    pub fn update(&mut self, input: Input, cfg: &Config) -> bool {
        let before = self.choice;
        let mut action_event = false;
        let reverse = cfg.reverse && input.shift;
        let click = input.left && !self.previous.left;
        let moved = (input.x, input.y) != (self.previous.x, self.previous.y);
        if cfg.pointer_control && !input.detached && (moved || click) {
            let slot = cfg.hit(input.x - self.anchor.0, input.y - self.anchor.1);
            self.choice.pointer(slot, click, reverse, cfg);
            action_event = click;
        }
        // A tap can disambiguate normal and independent bindings that have
        // the same stored keys. It also flags repeatable action edges.
        if let Some(index) = input.binding_index {
            if let Some(binding) = cfg.bindings.get(index)
                && !binding.cycle.as_ref().is_some_and(Vec::is_empty)
            {
                self.choice.binding(binding, cfg, reverse);
                action_event = true;
            }
        } else if let Some(k) = input.keys.iter().find(|k| !self.previous.keys.contains(k)) {
            // A release alone must not trigger the remaining key of a chord.
            action_event |= self.choice.key_press(&input.keys, k, cfg, reverse);
        }
        self.previous = input;
        action_event || self.choice != before
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use Action::*;
    fn input(keys: &[&str]) -> Input {
        Input {
            trigger: true,
            keys: keys.iter().map(|k| k.to_string()).collect(),
            ..Default::default()
        }
    }
    #[test]
    fn hold_repeat_and_chord() {
        let cfg = Config::default();
        let mut g = Gesture::new(&input(&[]));
        for (keys, want) in [
            (vec!["left"], Left),
            (vec!["left"], Left),
            (vec![], Left),
            (vec!["left"], LeftThird),
            (vec!["left", "up"], NW),
            (vec!["up"], NW),
            (vec!["space"], Maximize),
            (vec!["enter"], Center),
        ] {
            g.update(input(&keys), &cfg);
            assert_eq!(g.choice.action, Some(want));
        }
    }
    #[test]
    fn explicit_chords_are_unordered_and_take_precedence() {
        use crate::config::chord_identity;
        let mut cfg = Config::default();
        cfg.bindings.truncate(6);
        for (key, action) in [("up+left", Center), ("a+b+c", SW)] {
            cfg.bindings.push(Binding {
                key: key.into(),
                action,
                ..Default::default()
            });
        }
        cfg.validate().unwrap();
        let keys = cfg.keys();
        for component in ["up", "left", "a", "b", "c", "escape"] {
            assert_eq!(keys.iter().filter(|k| *k == component).count(), 1);
        }
        assert!(!keys.iter().any(|k| k.contains('+')));
        for order in [["up", "left"], ["left", "up"]] {
            let mut gesture = Gesture::new(&input(&[]));
            gesture.update(input(&order[..1]), &cfg);
            gesture.update(input(&order), &cfg);
            gesture.update(input(&order[..1]), &cfg);
            assert_eq!(gesture.choice.action, Some(Center));
        }
        assert_eq!(
            key_action(&input(&["b", "a", "c"]).keys, "c", &cfg),
            Some(SW)
        );
        assert_eq!(key_action(&input(&["b", "a"]).keys, "a", &cfg), None);
        assert_eq!(
            key_action(&input(&["up", "right"]).keys, "right", &cfg),
            None
        );
        for invalid in ["up+", "a+b+a", "a+b+c+d+e+f+g", "+", "up+escape"] {
            assert!(chord_identity(invalid).is_none());
        }
        cfg.bindings[0].key = "left+up".into();
        assert!(cfg.validate().is_err());
        cfg.bind(0, "left+up".into());
        cfg.validate().unwrap();
    }
    #[test]
    fn keyboard_cycles_can_be_edited_independently_of_the_radial_menu() {
        let mut cfg = Config {
            trigger: "right-control".into(),
            ..Default::default()
        };
        let top = cfg.bindings.iter_mut().find(|b| b.key == "up").unwrap();
        top.cycle = Some(vec![Center, Left, SE]);
        let mut gesture = Gesture::new(&input(&[]));
        for (shift, expected) in [(false, Center), (true, SE), (false, Center), (false, Left)] {
            let mut keys = input(&["up"]);
            keys.shift = shift;
            gesture.update(keys, &cfg);
            gesture.update(input(&[]), &cfg);
            assert_eq!(gesture.choice.action, Some(expected));
        }
        assert_eq!(cfg.cycle(0), CYCLES[0]);
        cfg.bindings[2].cycle = Some(vec![]);
        cfg.validate().unwrap();
        let before = gesture.choice;
        assert!(!gesture.update(input(&["up"]), &cfg));
        assert_eq!(gesture.choice, before);
    }
    #[test]
    fn switches_cycles_using_the_current_action_and_respects_explicit_shift() {
        let mut cfg = Config {
            trigger: "right-control".into(),
            ..Default::default()
        };
        cfg.bindings[2].cycle = Some(vec![Center, Left, SE]);
        cfg.bindings[3].cycle = Some(vec![SE, Center, Right]);
        let mut choice = Choice::default();
        choice.binding(&cfg.bindings[2], &cfg, false);
        assert_eq!(choice.action, Some(Center));
        choice.binding(&cfg.bindings[3], &cfg, false);
        assert_eq!(choice.action, Some(Right));
        choice.binding(&cfg.bindings[3], &cfg, true);
        assert_eq!(choice.action, Some(Center));
        cfg.bindings[3].key = "shift+down".into();
        choice.binding(&cfg.bindings[3], &cfg, true);
        assert_eq!(choice.action, Some(Right));

        cfg.trigger = "left-shift+left-alt".into();
        cfg.bindings[3].key = "down".into();
        choice.binding(&cfg.bindings[3], &cfg, true);
        assert_eq!(choice.action, Some(SE));
    }

    #[test]
    fn repeated_custom_entries_wrap_using_the_current_index() {
        let cfg = Config::default();
        let binding = Binding {
            key: "a".into(),
            action: Cycle,
            cycle: Some(vec![Custom, Custom, Custom]),
            ..Default::default()
        };
        let mut choice = Choice::default();
        for index in [0, 1, 2, 0] {
            choice.binding(&binding, &cfg, false);
            assert_eq!(choice.index, index);
        }
    }

    #[test]
    fn dispatched_bindings_select_by_index_and_repeat_even_with_identical_keys() {
        let mut cfg = Config::default();
        cfg.bindings[0].key = "cmd+a".into();
        cfg.bindings[1] = Binding {
            key: "cmd+a".into(),
            action: MoveLeft,
            bypass_trigger_key: true,
            ..Default::default()
        };
        let mut g = Gesture::new(&input(&[]));
        let mut event = input(&["cmd", "a"]);
        event.binding_index = Some(1);
        assert!(g.update(event.clone(), &cfg));
        assert_eq!(g.choice.action, Some(MoveLeft));
        assert!(g.update(event.clone(), &cfg));
        event.binding_index = None;
        assert!(!g.update(event, &cfg));
        assert!(!g.update(input(&[]), &cfg));
    }

    #[test]
    fn pointer_motion_cannot_replace_an_independent_keyboard_action_before_release() {
        let cfg = Config {
            bindings: vec![Binding {
                key: "ctrl+right".into(),
                action: Next,
                bypass_trigger_key: true,
                ..Default::default()
            }],
            ..Default::default()
        };
        let mut event = Input {
            detached: true,
            trigger: true,
            binding_index: Some(0),
            ..Default::default()
        };
        let mut gesture = Gesture::new(&event);
        assert!(gesture.update(event.clone(), &cfg));
        event.binding_index = None;
        event.x = -150.;
        assert!(!gesture.update(event, &cfg));
        assert_eq!(gesture.choice.action, Some(Next));
    }

    #[test]
    fn pointer_reverse_and_cancel() {
        let cfg = Config::default();
        let mut g = Gesture::new(&input(&[]));
        let mut i = input(&[]);
        i.x = 85.;
        g.update(i.clone(), &cfg);
        i.x = 105.;
        g.update(i.clone(), &cfg);
        assert_eq!(g.choice.action, Some(Right));
        i.left = true;
        i.shift = true;
        g.update(i.clone(), &cfg);
        assert_eq!(g.choice.action, Some(RightTwo));
        i.x = 0.;
        g.update(i, &cfg);
        assert_eq!(g.choice.action, None);
    }
}
