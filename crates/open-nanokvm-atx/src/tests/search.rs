//! どんな順に使い、どこで止まっても本体が使えることを、起こりうる状態をすべてたどって確かめる。

use std::{
    collections::HashMap,
    mem, ptr,
    sync::{LazyLock, Mutex},
    thread,
};

use anyhow::Result;
use layout::image::Kind;

use super::{after_15_minutes, unit::*};
use crate::{flags::Slot, machine::Machine};

const OLD: &str = "1.0.0";
const NEW: &str = "1.1.0";

type Event = (&'static str, fn(&mut Unit) -> Result<()>);

const ALWAYS: [Event; 5] = [
    ("電源を入れ直す", |unit| {
        unit.power_on();
        Ok(())
    }),
    ("落ちる", |unit| {
        unit.reset();
        Ok(())
    }),
    ("install", |unit| unit.run(Machine::install)),
    ("update 1.0.0", |unit| unit.run(update(OLD))),
    ("update 1.1.0", |unit| unit.run(update(NEW))),
];
const STOCK: [Event; 3] = [
    ("try 1.0.0", |unit| unit.run(try_out(OLD))),
    ("try 1.1.0", |unit| unit.run(try_out(NEW))),
    ("remove", |unit| unit.run(|machine| machine.remove(false))),
];
const OURS: [Event; 8] = [
    ("back", |unit| unit.run(Machine::back)),
    ("stock", |unit| unit.run(Machine::stock)),
    ("再起動する", Unit::restart),
    ("ログインする", |unit| unit.log_in()),
    ("サーバーが応答する", |unit| unit.machine().watch()),
    ("15分たつ", |unit| after_15_minutes(unit)),
    ("サーバーが応答しないまま15分たつ", |unit| {
        unit.serve(false);
        after_15_minutes(unit)?;
        unit.serve(true);
        Ok(())
    }),
    ("LANにつながらないまま15分たつ", |unit| {
        unit.put("sys/class/net/eth0/carrier_up_count", "0\n");
        after_15_minutes(unit)?;
        unit.put("sys/class/net/eth0/carrier_up_count", "1\n");
        Ok(())
    }),
];

struct State {
    running: Running,
    /// 起動に使う2つの側の、TF-A。
    tf_a: [Option<Kind>; 2],
    /// 電源を入れると起動するはずの、ログインのあったリリース。
    usual: Option<String>,
    /// 動いているリリースに、ログインがあった。
    is_confirmed: bool,
    waits_for_restart: bool,
    /// 初めて見つけたときの、1つ前の状態と、起きたこと。
    from: Option<(usize, &'static str)>,
    /// 起きることと、そのあとの状態。
    next: HashMap<&'static str, usize>,
    /// 起きることと、その途中で止まったときの状態。
    stops: HashMap<&'static str, Vec<usize>>,
}

#[derive(Default)]
struct Search {
    states: Mutex<(HashMap<String, usize>, Vec<State>)>,
    waiting: Mutex<Vec<(usize, Unit)>>,
}

impl Search {
    /// いまの状態の番号。初めてなら写しを取り、そこから起きることを、あとで調べる。
    fn see(&self, unit: &Unit, from: Option<(usize, &'static str)>) -> usize {
        let key = unit.key();
        let mut states = self.states.lock().unwrap();
        if let Some(&state) = states.0.get(&key) {
            return state;
        }
        let machine = unit.machine();
        let usual = machine.usual().unwrap();
        let state = states.1.len();
        states.0.insert(key, state);
        states.1.push(State {
            running: unit.running.clone(),
            tf_a: [Slot::A, Slot::B].map(|slot| machine.tf_a(slot).unwrap()),
            usual: usual.map(|(_, record)| record.version().into()),
            is_confirmed: machine.running.is_some() && machine.is_confirmed().unwrap(),
            waits_for_restart: machine.next().unwrap().is_some(),
            from,
            next: HashMap::new(),
            stops: HashMap::new(),
        });
        drop(states);
        self.waiting.lock().unwrap().push((state, unit.copy()));
        state
    }

    fn leave(&'static self, state: usize, unit: &Unit) {
        let own = match unit.running {
            Running::Stock => &STOCK[..],
            Running::Release(_) => &OURS,
            Running::Nothing => return,
        };
        for &(name, event) in ALWAYS.iter().chain(own) {
            let from = Some((state, name));
            let mut unit = unit.copy();
            let seen = unit.clone();
            WATCHER.set(Some(Box::new(move |crashed| {
                let mut stopped = seen.clone();
                if crashed {
                    stopped = seen.copy();
                    stopped.reset();
                }
                let stop = self.see(&stopped, from);
                let states = &mut self.states.lock().unwrap().1;
                states[state].stops.entry(name).or_default().push(stop);
            })));
            let _ = event(&mut unit); // 断られるものもある
            WATCHER.set(None);
            let next = self.see(&unit, from);
            self.states.lock().unwrap().1[state].next.insert(name, next);
        }
    }
}

static STATES: LazyLock<Vec<State>> = LazyLock::new(|| {
    let search: &'static Search = Box::leak(Box::default());
    search.see(&Unit::new(), None);
    loop {
        let level = Mutex::new(mem::take(&mut *search.waiting.lock().unwrap()));
        if level.lock().unwrap().is_empty() {
            break;
        }
        thread::scope(|scope| {
            for _ in 0..4 {
                scope.spawn(|| {
                    loop {
                        let Some((state, unit)) = level.lock().unwrap().pop() else {
                            break;
                        };
                        search.leave(state, &unit);
                    }
                });
            }
        });
    }
    mem::take(&mut search.states.lock().unwrap().1)
});

impl State {
    fn after(&self, event: &str) -> &Self {
        &STATES[self.next[event]]
    }

    /// 利用者にできることだけで、ある状態に移れるか。
    fn leads_to(&self, goal: impl Fn(&Self) -> bool, choose: impl Fn(&Self) -> &str) -> bool {
        let mut state = self;
        for _ in 0..10 {
            if goal(state) {
                return true;
            }
            state = state.after(match (&state.running, state.waits_for_restart) {
                (Running::Release(_), true) => "再起動する",
                (_, true) => "落ちる",
                _ => choose(state),
            });
        }
        false
    }
}

/// どの状態でも決まりが守られているか。違うときは、そこに至るまでに起きたことを出す。
fn always(rule: &str, holds: impl Fn(&State) -> bool) {
    for (index, state) in STATES.iter().enumerate() {
        if state.running == Running::Nothing || holds(state) {
            continue;
        }
        let mut story = Vec::new();
        let mut at = index;
        while let Some((before, event)) = STATES[at].from {
            let stopped = STATES[before].next[event] != at;
            story.push(format!("{event}{}", if stopped { "(途中)" } else { "" }));
            at = before;
        }
        story.reverse();
        panic!("{rule}: {}", story.join(", "));
    }
}

#[test]
fn something_always_starts() {
    let survives = |state: &State, event| state.after(event).running != Running::Nothing;
    always("落ちても、何かが起動する", |state| {
        survives(state, "落ちる")
    });
    always(
        "A側のTF-Aが書きかけでなければ、電源を入れ直しても、何かが起動する",
        |state| survives(state, "電源を入れ直す") == state.tf_a[0].is_some(),
    );
    always(
        "A側のTF-Aを書くのは、installとremoveで1回ずつ",
        |state| {
            state.stops.iter().all(|(event, stops)| {
                let is_torn = |stop: &&usize| STATES[**stop].tf_a[0].is_none();
                let may_write = ["install", "remove"].contains(event);
                state.tf_a[0].is_none()
                    || stops.iter().filter(is_torn).count() <= usize::from(may_write)
            })
        },
    );
}

#[test]
fn power_on_starts_the_last_proven_release() {
    always(
        "電源を入れると、最後にログインのあったリリースか、純正が起動する",
        |state| {
            let started = state.after("電源を入れ直す");
            match (&state.tf_a[0], &state.usual) {
                (None, _) => true,
                (Some(Kind::Ours), Some(version)) => {
                    started.is_confirmed && started.running == Running::Release(version.clone())
                }
                // ほかに起動できるリリースがなければ、まだログインのないものでも起動する
                (Some(Kind::Ours), None) => !started.is_confirmed,
                _ => started.running == Running::Stock,
            }
        },
    );
}

#[test]
fn the_stock_system_can_always_be_reached() {
    always("片側は純正のまま", |state| {
        state.tf_a.contains(&Some(Kind::Stock))
    });
    always("落ち続ければ、純正になる", |state| {
        let crashes = (0..3).fold(state, |state, _| state.after("落ちる"));
        crashes.running == Running::Stock
    });
    always("跡を残さずに取り除ける", |state| {
        let is_new = |state: &State| state.from.is_none();
        state.leads_to(is_new, |state| match state.running {
            Running::Stock if ptr::eq(state, state.after("remove")) => "落ちる",
            Running::Stock => "remove",
            _ => "stock",
        })
    });
}

#[test]
fn an_unproven_release_does_not_stay() {
    always(
        "ログインがなければ、前に動いていたものに戻る",
        |state| {
            let events = [
                "落ちる",
                "再起動する",
                "15分たつ",
                "サーバーが応答しないまま15分たつ",
                "LANにつながらないまま15分たつ",
            ];
            let goes_back = |event| {
                let mut next = state.after(event);
                if state.usual.is_none() && event == "落ちる" {
                    next = next.after(event); // 戻る先がなければ、もう一度だけ起動する
                }
                next.running == Running::Stock || next.is_confirmed
            };
            state.running == Running::Stock
                || state.is_confirmed
                || events.into_iter().all(goes_back)
        },
    );
}

#[test]
fn only_a_login_proves_a_release() {
    let updates = ["update 1.0.0", "update 1.1.0"];
    always(
        "ログインがなければ、installとupdateは何も変えない",
        |state| {
            let mut events = updates.into_iter().chain(["install"]);
            state.running == Running::Stock
                || state.is_confirmed
                || events.all(|event| ptr::eq(state, state.after(event)))
        },
    );
    always(
        "更新しても、使えているリリースは残る",
        |state| {
            let mut after = updates.into_iter().map(|event| state.after(event));
            !state.is_confirmed || after.all(|next| next.usual == state.usual)
        },
    );
}

#[test]
fn a_proven_release_stays_while_it_can_be_reached() {
    always(
        "ログインがあり、サーバーが応答すれば、使い続けられる",
        |state| {
            let is_same = |next: &State| next.running == state.running && next.is_confirmed;
            // 再起動を待っている間と、TF-Aを書いている途中で止まったあとは、ほかの決まりに従う
            if !state.is_confirmed
                || state.waits_for_restart
                || !state.tf_a.contains(&Some(Kind::Ours))
            {
                return true;
            }
            let settled = state.after("15分たつ");
            is_same(state.after("サーバーが応答する").after("再起動する"))
                && is_same(settled.after("落ちる"))
                && settled.after("落ちる").after("落ちる").running == Running::Stock
                && state.after("サーバーが応答しないまま15分たつ").running == Running::Stock
        },
    );
}

#[test]
fn every_state_leads_to_a_working_installation() {
    let is_ours = |state: &State| state.tf_a == [Some(Kind::Ours), Some(Kind::Stock)];
    always(
        "新しいリリースを、ふだん使えるようにできる",
        |state| {
            let is_done = |state: &State| {
                is_ours(state)
                    && state.is_confirmed
                    && state.running == Running::Release(NEW.into())
            };
            state.leads_to(is_done, |state| match &state.running {
                Running::Stock if state.tf_a[0].is_none() => "remove",
                Running::Stock if is_ours(state) && state.usual.is_some() => "install",
                Running::Stock if is_ours(state) => "update 1.1.0",
                Running::Stock => "try 1.0.0",
                _ if !state.is_confirmed => "ログインする",
                Running::Release(_) if is_ours(state) => "update 1.1.0",
                // B側のTF-Aを書いている途中で止まっていると、installは断られる
                _ if state.tf_a[1].is_none() => "stock",
                _ => "install",
            })
        },
    );
}
