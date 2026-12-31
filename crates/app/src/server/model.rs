//! The models of the server, their keys and what they cost.

use std::sync::Arc;

use rust_glass::prelude::*;
use serde_json::{Value, json};

use crate::look;
use crate::shell::Shell;
use crate::value::Read;
use crate::words::{dollars, number, t, tf};

/// Addresses that answer the requests of Cortex; any other can be typed.
const PLACES: [(&str, &str); 9] = [
    ("Ollama", "http://localhost:11434"),
    ("LM Studio", "http://localhost:1234"),
    ("llama.cpp", "http://localhost:8080"),
    ("OpenRouter", "https://openrouter.ai/api/v1"),
    ("OpenAI", "https://api.openai.com/v1"),
    ("Anthropic", "https://api.anthropic.com/v1"),
    (
        "Google Gemini",
        "https://generativelanguage.googleapis.com/v1beta/openai",
    ),
    ("DeepSeek", "https://api.deepseek.com/v1"),
    ("Mistral", "https://api.mistral.ai/v1"),
];

/// Each model is chosen independently; the one of the chat also does the work
/// that has none of its own.
#[derive(Clone, Copy, PartialEq)]
pub enum Role {
    Chat,
    Search,
    Jobs,
    News,
    Mail,
}

const WORK: [Role; 3] = [Role::Jobs, Role::News, Role::Mail];

/// What is typed for a model that is not connected yet.
struct Typed {
    address: String,
    key: String,
    wanted: String,
    /// None until the address was asked.
    names: Option<Vec<String>>,
}

impl Default for Typed {
    fn default() -> Self {
        Self::at(PLACES[0].1)
    }
}

impl Typed {
    fn at(address: &str) -> Self {
        Self {
            address: address.to_string(),
            key: String::new(),
            wanted: String::new(),
            names: None,
        }
    }
}

#[derive(Default)]
pub struct State {
    typed: [Typed; 5],
    /// The role whose key is being replaced, and the new key.
    changing: Option<(Role, String)>,
    /// Prices and limit as they are typed.
    amounts: Option<Amounts>,
}

/// The limit, and the prices for the chat and for `WORK`.
struct Amounts {
    limit: String,
    prices: [[String; 2]; 4],
}

fn is_far(address: &str) -> bool {
    address.trim().starts_with("https://")
}

impl Role {
    fn word(self) -> &'static str {
        match self {
            Self::Chat => "chat",
            Self::Search => "search",
            Self::Jobs => "jobs",
            Self::News => "news",
            Self::Mail => "mail",
        }
    }

    fn text(self, name: &str) -> &'static str {
        t(&format!("models.{}.{name}", self.word()))
    }

    /// Its model, as the server tells it.
    fn model(self, state: &Value) -> &Value {
        match self {
            Self::Chat => &state["model"],
            _ => &state[format!("{}Model", self.word())],
        }
    }

    fn path(self) -> &'static str {
        match self {
            Self::Search => "/api/search-model",
            _ => "/api/model",
        }
    }

    fn typed(self, shell: &mut Shell) -> &mut Typed {
        &mut shell.there.model.typed[self as usize]
    }
}

/// Connect a model, or with empty texts disconnect the one that is in use.
fn use_model(shell: &mut Shell, role: Role, address: &str, name: &str, key: &str) {
    let input = json!({ "address": address, "name": name, "key": key, "for": role.word() });
    let name = name.to_string();
    shell.call("POST", role.path(), input, move |shell, _| {
        *role.typed(shell) = Typed::default();
        shell.there.model.amounts = None;
        if !name.is_empty() {
            shell.say(tf("connected", &[&name]));
        }
        super::load(shell);
    });
}

pub fn show(ui: &mut Ui, shell: &mut Shell, state: &Value, role: Role) {
    let model = role.model(state);
    if model.is_null() {
        look::section(ui, role.text("title"), |ui| choose(ui, shell, role));
    } else {
        connected(ui, shell, role, model);
    }
}

/// Other models for some work, folded away: most people need one.
pub fn show_work(ui: &mut Ui, shell: &mut Shell, state: &Value) {
    ui.collapsing(t("workModels"), |ui| {
        look::note(ui, t("workModelsText"));
        for role in WORK {
            show(ui, shell, state, role);
        }
    });
}

fn choose(ui: &mut Ui, shell: &mut Shell, role: Role) {
    ui.label(role.text("none"));
    let typed = role.typed(shell);
    let mut names: Vec<&str> = PLACES.iter().map(|p| p.0).collect();
    names.push(t("otherPlace"));
    let known = PLACES.iter().position(|p| p.1 == typed.address);
    let mut place = known.unwrap_or(PLACES.len());
    if look::choose(ui, t("place"), &mut place, &names) {
        *typed = Typed::at(PLACES.get(place).map_or("", |p| p.1));
    }
    let before = typed.address.clone();
    if look::field(ui, t("address"), &mut typed.address, "https://") {
        // Another place has other models, and must not get this key.
        typed.names = None;
        if is_far(&before) != is_far(&typed.address) {
            typed.key.clear();
        }
    }
    if is_far(&typed.address) {
        look::key_field(ui, t("key"), &mut typed.key);
        look::note(ui, t("keyText"));
        look::note(ui, role.text("leaves"));
    }
    if look::main_button(ui, t("search")) {
        let input = json!({ "address": typed.address.trim(), "key": typed.key });
        let asked = typed.address.clone();
        shell.call("POST", "/api/model/names", input, move |shell, found| {
            let typed = role.typed(shell);
            if typed.address == asked {
                let names = found.list("names").iter().filter_map(Value::as_str);
                typed.names = Some(names.map(str::to_string).collect());
            }
        });
    }
    let typed = role.typed(shell);
    let Some(all) = typed.names.clone() else {
        return;
    };
    look::field(ui, t("wanted"), &mut typed.wanted, "");
    let (shown, more) = fitting(role, &all, typed.wanted.trim());
    let mut chosen = None;
    if shown.is_empty() {
        look::note(ui, t("noNames"));
    }
    for name in shown {
        look::line(
            ui,
            |ui| {
                ui.label(&name);
            },
            |ui| {
                if look::small_button(ui, t("use")) {
                    chosen = Some(name.clone());
                }
            },
        );
    }
    if more > 0 {
        look::note(ui, &tf("moreModels", &[&more]));
    }
    if let Some(name) = chosen {
        let typed = role.typed(shell);
        let (address, key) = (typed.address.trim().to_string(), typed.key.clone());
        use_model(shell, role, &address, &name, &key);
    }
}

/// The models that fit what is typed, and at the end what is typed itself:
/// some providers do not list all they have. Then how many are left out.
fn fitting(role: Role, all: &[String], wanted: &str) -> (Vec<String>, usize) {
    const SHOWN: usize = 10;
    const FOR_TEXTS: [&str; 4] = ["embed", "bge", "e5", "minilm"];
    let small = wanted.to_lowercase();
    let mut fits: Vec<&String> = all
        .iter()
        .filter(|n| n.to_lowercase().contains(&small))
        .collect();
    let for_texts = |n: &&String| FOR_TEXTS.iter().any(|w| n.to_lowercase().contains(w));
    if role == Role::Search && fits.iter().any(for_texts) {
        fits.retain(for_texts);
    }
    let more = fits.len().saturating_sub(SHOWN);
    let mut shown: Vec<String> = fits.into_iter().take(SHOWN).cloned().collect();
    if !wanted.is_empty() && !all.iter().any(|n| n == wanted) {
        shown.push(wanted.to_string());
    }
    (shown, more)
}

fn connected(ui: &mut Ui, shell: &mut Shell, role: Role, model: &Value) {
    let address = model.text("address").to_string();
    let disconnect = |ui: &mut Ui| {
        if look::small_button(ui, t("disconnect")) {
            use_model(shell, role, "", "", "");
        }
    };
    look::card(ui, role.text("title"), disconnect, |ui| {
        ui.label(&tf("modelOn", &[&model.text("name"), &address]));
    });
    if !model.is("far") {
        return;
    }
    let has_key = model.is("hasKey");
    look::panel(ui, |ui| {
        look::note(ui, role.text("leaves"));
        let changing = matches!(&shell.there.model.changing, Some((r, _)) if *r == role);
        look::line(
            ui,
            |ui| {
                ui.label(t(if has_key { "keyKept" } else { "keyMissing" }));
            },
            |ui| {
                let button = if has_key { "keyChange" } else { "keyEnter" };
                if look::small_button(ui, t(button)) {
                    shell.there.model.changing = (!changing).then(|| (role, String::new()));
                }
            },
        );
        let Some((_, key)) = shell.there.model.changing.as_mut().filter(|c| c.0 == role) else {
            return;
        };
        look::key_field(ui, t("key"), key);
        look::note(ui, t("keyText"));
        let mut new = None;
        ui.horizontal(|ui| {
            if look::main_button(ui, t("keySave")) && !key.trim().is_empty() {
                new = Some(key.clone());
            }
            if has_key && look::danger_button(ui, t("keyRemove")) {
                new = Some(String::new());
            }
        });
        if let Some(key) = new {
            save_key(shell, &address, &key);
        }
    });
}

fn save_key(shell: &mut Shell, address: &str, key: &str) {
    let said = if key.is_empty() {
        "keyRemoved"
    } else {
        "keySaved"
    };
    let input = json!({ "address": address, "key": key });
    shell.call("POST", "/api/model/key", input, move |shell, _| {
        shell.there.model.changing = None;
        shell.say(t(said));
        super::load(shell);
    });
}

/// An amount that is typed with a comma or a point; none when empty.
fn amount(text: &str) -> Option<Option<f64>> {
    let text = text.trim().replace(',', ".");
    if text.is_empty() {
        return Some(None);
    }
    let value: f64 = text.parse().ok()?;
    (value.is_finite() && value >= 0.0).then_some(Some(value))
}

pub fn spending(ui: &mut Ui, shell: &mut Shell, state: &Value) {
    let spent = &state["spending"];
    let far = WORK.map(|r| r.model(state).is("far"));
    if !state["model"].is("far") && !far.contains(&true) && spent.whole("read") == 0 {
        return;
    }
    let typed = |v: &Value| v.as_f64().map(|n| n.to_string()).unwrap_or_default();
    let price = |p: &Value| [typed(&p["read"]), typed(&p["written"])];
    let amounts = shell.there.model.amounts.get_or_insert_with(|| {
        let [jobs, news, mail] = WORK.map(|r| price(&spent["others"][r.word()]));
        Amounts {
            limit: typed(&spent["limit"]),
            prices: [price(&spent["price"]), jobs, news, mail],
        }
    });
    let mut save = false;
    look::section(ui, t("spending"), |ui| {
        let sum = dollars(spent.real("dollars"));
        let (read, written) = (number(spent.count("read")), number(spent.count("written")));
        ui.label(&tf("spent", &[&sum, &read, &written]));
        if spent.count("unpriced") > 0 {
            look::note(ui, &tf("unpriced", &[&number(spent.count("unpriced"))]));
        }
        look::note(ui, t("spendingText"));
        for (at, price) in amounts.prices.iter_mut().enumerate() {
            // The first is that of the chat.
            if let Some(work) = at.checked_sub(1) {
                if !far[work] {
                    continue;
                }
                look::strong(ui, WORK[work].text("title"));
            }
            // Each price needs fields of its own.
            let id = ui.make_id(("price", at));
            ui.scope_id(id, |ui| {
                look::field(ui, t("priceRead"), &mut price[0], "");
                look::field(ui, t("priceWritten"), &mut price[1], "");
            });
        }
        look::field(ui, t("limit"), &mut amounts.limit, "");
        look::note(ui, t("limitText"));
        save = look::main_button(ui, t("saveAmounts"));
    });
    if !save {
        return;
    }
    let Some(input) = spending_input(amounts, far) else {
        return shell.say(t("amountWrong"));
    };
    shell.call("POST", "/api/spending", input, |shell, changed| {
        if let (Some(state), Some(changed)) = (&mut shell.state, changed.as_object()) {
            let state = Arc::make_mut(state);
            for (name, value) in changed {
                state[name] = value.clone();
            }
        }
        shell.there.model.amounts = None;
        shell.say(t("saved"));
    });
}

/// What is sent for these amounts; none if one is no amount or half a price.
fn spending_input(amounts: &Amounts, far: [bool; 3]) -> Option<Value> {
    let price = |[read, written]: &[String; 2]| {
        let (read, written) = (amount(read)?, amount(written)?);
        (read.is_none() == written.is_none()).then(|| json!({ "read": read, "written": written }))
    };
    let mut input = price(&amounts.prices[0])?;
    input["limit"] = json!(amount(&amounts.limit)?);
    input["others"] = json!({});
    for (at, role) in WORK.iter().enumerate().filter(|w| far[w.0]) {
        input["others"][role.word()] = price(&amounts.prices[at + 1])?;
    }
    Some(input)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_that_is_not_listed_can_be_used() {
        let all = ["gpt-x", "text-embed-1"].map(str::to_string);
        assert_eq!(fitting(Role::Search, &all, "").0, ["text-embed-1"]);
        assert_eq!(fitting(Role::Chat, &all, "gpt").0, ["gpt-x", "gpt"]);
        assert_eq!(fitting(Role::Chat, &all, "gpt-x").0, ["gpt-x"]);
    }

    #[test]
    fn only_prices_that_are_shown_are_sent() {
        let pair = |a: &str, b: &str| [a.to_string(), b.to_string()];
        let mut amounts = Amounts {
            limit: "5".into(),
            prices: [
                pair("1", "2"),
                pair("", "3"),
                pair("0,1", "0"),
                pair("", ""),
            ],
        };
        let input = spending_input(&amounts, [false, true, false]).unwrap();
        let news = json!({ "news": { "read": 0.1, "written": 0.0 } });
        assert_eq!((&input["limit"], &input["others"]), (&json!(5.0), &news));
        assert!(spending_input(&amounts, [true, true, false]).is_none());
        amounts.limit = "x".into();
        assert!(spending_input(&amounts, [false; 3]).is_none());
    }

    #[test]
    fn amounts_are_read_as_people_type_them() {
        assert_eq!(amount(" 0,5 "), Some(Some(0.5)));
        assert_eq!(amount(""), Some(None));
        assert_eq!(amount("-1"), None);
        assert_eq!(amount("x"), None);
    }
}
