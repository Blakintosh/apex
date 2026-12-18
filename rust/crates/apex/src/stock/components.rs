//! The Components window (Tools > Components, AP-DATA-39, C# `ComponentsViewModel`): which Mod Tools components this
//! install has and how they stand, from the stock helper's `status` and the per-install component registry checked
//! against the disk. Every Mod Tools app shows the same list; the heading says whether stock assets can be used
//! directly.
//!
//! "Install" for the Stock Library does what 0.4.4's did: the helper has no release feed yet, so it points Apex at a
//! stocklib.exe that is already on this machine (the stock helper panel).

use ap_files::components::{AUTO_LOD_CAPABILITY, ComponentRegistry, RegisteredComponent};
use ap_model::query::group_thousands;
use ap_stock::{CancelToken, StockStatus};
use titanium::prelude::*;

use super::{Changed, Job, Stock, spawn_call_in};

/// How a component stands in the list.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    Ok,
    Warn,
    Off,
}

/// What a row's button does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    /// Points Apex at an existing stocklib.exe.
    InstallHelper,
    BuildIndex,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Row {
    pub state: State,
    pub name: String,
    pub status: String,
    pub detail: String,
    pub action: Option<(&'static str, Action)>,
}

impl Row {
    fn new(state: State, name: &str, status: impl Into<String>, detail: impl Into<String>) -> Self {
        Row { state, name: name.to_owned(), status: status.into(), detail: detail.into(), action: None }
    }

    fn with(mut self, label: &'static str, action: Action) -> Self {
        self.action = Some((label, action));
        self
    }
}

/// What the rows are worked out from.
pub struct Inputs<'a> {
    pub status: &'a StockStatus,
    /// The helper is installed (or a backend stands in for it).
    pub helper_installed: bool,
    pub index_exists: bool,
    pub refreshing: bool,
    pub registry: &'a [RegisteredComponent],
    pub apex_version: &'a str,
}

/// The pill beside the title.
pub fn pill(status: &StockStatus) -> &'static str {
    if status.use_directly.ok { "Use directly is on" } else { "Use directly is off" }
}

/// The rows, from the registry and what the helper reported.
#[allow(clippy::too_many_lines, reason = "one block per component, in the order the list shows them")]
pub fn rows(i: &Inputs<'_>) -> Vec<Row> {
    let s = i.status;
    let entry = |id: &str| i.registry.iter().find(|r| r.id.eq_ignore_ascii_case(id));
    let mut rows = vec![Row::new(State::Ok, "Apex", format!("{} · this app", i.apex_version), "Edit GDT assets with live previews.")];

    // Stock Library: the helper and its index
    if !i.helper_installed {
        rows.push(
            Row::new(
                State::Off,
                "Stock Library",
                "helper not installed",
                "Search the game's own assets next to yours, preview them and copy them into a map. It needs the BO3 Mod Tools stock helper (stocklib.exe).",
            )
            .with("Install", Action::InstallHelper),
        );
    } else if !s.browse.ok && s.known {
        let status = if s.stocklib_version.is_empty() { "no usable index".to_owned() } else { format!("{} · no usable index", s.stocklib_version) };
        let mut row = Row::new(State::Warn, "Stock Library", status, s.browse.note());
        if !i.refreshing {
            row = row.with("Build index", Action::BuildIndex);
        }
        rows.push(row);
    } else if !s.known {
        let mut row = Row::new(
            State::Off,
            "Stock Library",
            if i.index_exists { "checking" } else { "no index yet" },
            if i.index_exists {
                "Asking the helper how the install stands…"
            } else {
                "Built once, when you ask or first open a stock view (about 1-3 minutes)."
            },
        );
        if !i.refreshing && !i.index_exists {
            row = row.with("Build index", Action::BuildIndex);
        }
        rows.push(row);
    } else {
        let version = if s.stocklib_version.is_empty() { String::new() } else { format!("{} · ", s.stocklib_version) };
        rows.push(Row::new(
            State::Ok,
            "Stock Library",
            format!("{version}{} assets", group_thousands(usize::try_from(s.assets).unwrap_or(0))),
            "Stock assets in search, previews and Create local copy.",
        ));
    }

    // Dragon: the helper's verdict when it answered, else the registry entry
    let dragon = entry("dragon");
    let about = "The linker that can take stock assets straight from the game's files and make the auto LODs the preview shows.";
    if s.known && s.dragon_present && s.use_directly.ok {
        let version = if s.dragon_version.is_empty() { "installed · ".to_owned() } else { format!("{} · ", s.dragon_version) };
        let warning = s.use_directly.warnings.first().map(|w| format!(" {w}")).unwrap_or_default();
        rows.push(Row::new(
            State::Ok,
            "Dragon",
            format!("{version}{}", s.dragon_capabilities.join(", ")),
            format!("Blackbird links with Dragon, so stock assets can be used directly with no copies.{warning}"),
        ));
    } else if s.known && s.dragon_present {
        rows.push(Row::new(
            State::Warn,
            "Dragon",
            if s.dragon_version.is_empty() { "installed".to_owned() } else { format!("{} · installed", s.dragon_version) },
            s.use_directly.note(),
        ));
    } else if let Some(d) = dragon.filter(|d| d.current) {
        let version = if d.version.is_empty() { "installed · ".to_owned() } else { format!("{} · ", d.version) };
        rows.push(Row::new(
            State::Ok,
            "Dragon",
            format!("{version}{}", d.capabilities.join(", ")),
            if d.capabilities.iter().any(|c| c == AUTO_LOD_CAPABILITY) { "Previews show the auto LODs Dragon makes." } else { about },
        ));
    } else if let Some(d) = dragon {
        rows.push(Row::new(
            State::Warn,
            "Dragon",
            if d.version.is_empty() { "entry out of date".to_owned() } else { format!("{} · entry out of date", d.version) },
            "Dragon's entry doesn't match the file on disk. It is written again on Dragon's next link.",
        ));
    } else {
        rows.push(Row::new(
            State::Off,
            "Dragon",
            "not installed",
            if s.known && !s.use_directly.note().is_empty() { s.use_directly.note() } else { about.to_owned() },
        ));
    }

    // Blackbird
    let blackbird = entry("blackbird");
    let builds = "Builds, runs and publishes your mods.";
    if s.known && !s.blackbird_version.is_empty() {
        rows.push(Row::new(State::Ok, "Blackbird", s.blackbird_version.clone(), builds));
    } else if let Some(b) = blackbird.filter(|b| b.current) {
        rows.push(Row::new(State::Ok, "Blackbird", if b.version.is_empty() { "installed".to_owned() } else { b.version.clone() }, builds));
    } else if s.known && s.blackbird_settings_found {
        rows.push(Row::new(
            State::Ok,
            "Blackbird",
            "installed",
            format!("{builds} This Blackbird doesn't report to the component list yet; Apex goes by its settings."),
        ));
    } else {
        rows.push(Row::new(State::Off, "Blackbird", "not installed", builds));
    }

    // Radiant: only the helper checks the plugin
    if !s.known {
        rows.push(Row::new(State::Off, "Radiant integration", "unknown", "The Stock Library helper checks the Radiant plugin."));
    } else if s.radiant.ok {
        rows.push(Row::new(State::Ok, "Radiant integration", "StockLibrary plugin", "Stock models in Radiant's model browser."));
    } else {
        rows.push(Row::new(
            State::Warn,
            "Radiant integration",
            if s.radiant_plugin_present { "plugin installed" } else { "plugin not found" },
            s.radiant.note(),
        ));
    }

    // Everything else that wrote an entry (Ultrasound, ...), from the helper and the registry
    let mut others: Vec<(String, String)> = s.others.iter().map(|o| (o.id.clone(), o.version.clone())).collect();
    for r in i.registry.iter().filter(|r| r.current && !matches!(r.id.as_str(), "stocklib" | "dragon" | "blackbird")) {
        if !others.iter().any(|(id, _)| id.eq_ignore_ascii_case(&r.id)) {
            others.push((r.id.clone(), r.version.clone()));
        }
    }
    let ultrasound = others.iter().find(|(id, _)| id.eq_ignore_ascii_case("ultrasound"));
    // Ultrasound doesn't write its entry yet: not finding one says nothing about whether it is installed
    rows.push(match ultrasound {
        Some((_, version)) => Row::new(
            State::Ok,
            "Ultrasound",
            if version.is_empty() { "installed".to_owned() } else { version.clone() },
            "Replaces the Mod Tools sound converter.",
        ),
        None => Row::new(
            State::Off,
            "Ultrasound",
            "not reported",
            "Replaces the Mod Tools sound converter. It doesn't report itself to the component list yet.",
        ),
    });
    for (id, version) in others.iter().filter(|(id, _)| !id.eq_ignore_ascii_case("ultrasound")) {
        rows.push(Row::new(State::Ok, id, if version.is_empty() { "installed".to_owned() } else { version.clone() }, ""));
    }
    rows
}

pub struct ComponentsView {
    stock: Entity<Stock>,
    install: String,
    registry: Vec<RegisteredComponent>,
    checking: bool,
    check: Option<Job>,
    _follow: Subscription,
}

impl ComponentsView {
    fn new(stock: Entity<Stock>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let install = stock.read(cx).bo3.as_ref().map(|p| p.to_string_lossy().into_owned()).unwrap_or_default();
        let follow = cx.subscribe(&stock, |_: &mut Self, _, _: &Changed, cx| cx.notify());
        let mut view = ComponentsView { stock, install, registry: Vec::new(), checking: false, check: None, _follow: follow };
        view.refresh(window, cx);
        view
    }

    /// What the page shows is checked again now: the install may have changed since Apex started.
    fn refresh(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.checking = true;
        let library = self.stock.read(cx).library.clone();
        let install = self.install.clone();
        self.check = Some(spawn_call_in(
            window,
            cx,
            move |cancel: &CancelToken| {
                library.refresh_status(None, cancel);
                ComponentRegistry::from_system().map(|r| r.list(Some(&install))).unwrap_or_default()
            },
            |this: &mut Self, registry: Vec<RegisteredComponent>, window, _| {
                this.registry = registry;
                this.checking = false;
                window.refresh();
            },
        ));
        cx.notify();
    }

    fn act(&mut self, action: Action, window: &mut Window, cx: &mut Context<Self>) {
        match action {
            Action::InstallHelper => super::helper_panel::open(window, cx),
            Action::BuildIndex => self.stock.update(cx, |s, cx| s.build_index(cx)),
        }
    }
}

impl Render for ComponentsView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let entity = cx.entity();
        let stock = self.stock.read(cx);
        let status = stock.library.status();
        let list = rows(&Inputs {
            status: &status,
            helper_installed: stock.can_ask(),
            index_exists: stock.library.db().is_some_and(|db| db.exists()),
            refreshing: stock.library.is_refreshing(),
            registry: &self.registry,
            apex_version: env!("CARGO_PKG_VERSION"),
        });
        let mut body = vstack().gap(Space::S0).scroll("components");
        for (n, row) in list.iter().enumerate() {
            let (icon, intent, label) = match row.state {
                State::Ok => (Icon::Check, Some(Intent::Positive), "Installed"),
                State::Warn => (Icon::Warning, Some(Intent::Caution), "Needs attention"),
                State::Off => (Icon::CircleDashed, None, "Not installed"),
            };
            let mut line = hstack()
                .gap(Space::S3)
                .align(Align::Start)
                .pad_y(Space::S3)
                .child(Glyph::new(icon, intent, label))
                .child(
                    vstack()
                        .width(Width::FieldMedium)
                        .gap(Space::S0_5)
                        .child(text(Text::BodyStrong, row.name.clone()))
                        .child(text(Text::MonoSmall, row.status.clone()).fg(Fg::Subtle)),
                )
                .child(vstack().grow().child(text(Text::Body, row.detail.clone()).fg(Fg::Muted)));
            if let Some((label, action)) = row.action {
                let this = entity.clone();
                let button = Button::new(("component-action", n), label).size(ControlSize::Compact).on_click(move |_, window, cx| {
                    this.update(cx, |v, cx| v.act(action, window, cx));
                });
                line = line.child(vstack().width(Width::FieldShort).child(button.kind(ButtonKind::Primary)));
            }
            body = body.child(line).child(divider());
        }
        let again = entity.clone();
        let checking = self.checking;
        ToolShell::new("Components")
            .subtitle(format!("For {}", self.install))
            .body(
                vstack()
                    .grow()
                    .gap(Space::S2)
                    .child(
                        hstack()
                            .gap(Space::S3)
                            .align(Align::Center)
                            .child(Badge::new(pill(&status)).intent(if status.use_directly.ok { Intent::Accent } else { Intent::Caution }))
                            .child(spacer())
                            .child(
                                Button::new("components-check", "Check again")
                                    .kind(ButtonKind::Link)
                                    .size(ControlSize::Compact)
                                    .busy(checking)
                                    .on_click(move |_, window, cx| again.update(cx, |v, cx| v.refresh(window, cx))),
                            ),
                    )
                    .child(body),
            )
            .status(text(
                Text::Caption,
                "Every Mod Tools app shows this same list. Stock Library and Dragon are picked up automatically when they're installed.",
            ))
    }
}

/// Opens the Components window, or brings it forward.
pub fn open(cx: &mut App) {
    let Some(stock) = Stock::get(cx) else { return };
    super::open_once("components", cx, |cx| {
        let opening = titanium::overlay::open_tool_window("Components", (820., 560.), (600., 360.), cx, move |window, cx| {
            cx.new(|cx| ComponentsView::new(stock, window, cx))
        });
        cx.spawn(async move |_| opening.await.map(|(handle, _)| handle))
    });
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn registered(id: &str, version: &str, current: bool, caps: &[&str]) -> RegisteredComponent {
        RegisteredComponent {
            id: id.into(),
            version: version.into(),
            path: "x".into(),
            current,
            capabilities: caps.iter().map(|c| (*c).to_owned()).collect(),
        }
    }

    fn names(rows: &[Row]) -> Vec<&str> {
        rows.iter().map(|r| r.name.as_str()).collect()
    }

    #[test]
    fn ap_shots_57_the_rows_are_apex_stock_library_dragon_blackbird_radiant_ultrasound() {
        let status = StockStatus::unknown("", "");
        let r = rows(&Inputs { status: &status, helper_installed: false, index_exists: false, refreshing: false, registry: &[], apex_version: "0.4.4" });
        assert_eq!(names(&r), ["Apex", "Stock Library", "Dragon", "Blackbird", "Radiant integration", "Ultrasound"]);
        assert_eq!(r[0].status, "0.4.4 · this app");
        assert_eq!(r[1].status, "helper not installed");
        assert_eq!(r[1].action, Some(("Install", Action::InstallHelper)));
        assert_eq!(r[2].state, State::Off);
        assert_eq!(r[4].status, "unknown");
        assert_eq!(r[5].status, "not reported");
    }

    #[test]
    fn ap_shots_57_a_helper_without_an_answer_offers_the_index_only_when_there_is_none() {
        let status = StockStatus::unknown("", "");
        let none = rows(&Inputs { status: &status, helper_installed: true, index_exists: false, refreshing: false, registry: &[], apex_version: "1" });
        assert_eq!(none[1].status, "no index yet");
        assert_eq!(none[1].action, Some(("Build index", Action::BuildIndex)));
        let there = rows(&Inputs { status: &status, helper_installed: true, index_exists: true, refreshing: false, registry: &[], apex_version: "1" });
        assert_eq!(there[1].status, "checking");
        assert_eq!(there[1].action, None);
    }

    #[test]
    fn ap_shots_57_what_the_helper_reported_fills_the_rows() {
        let status = StockStatus::parse_with(
            &json!({
                "verdicts": {"browse": {"ok": true}, "clone": {"ok": true}, "radiant": {"ok": true}, "use_directly": {"ok": true, "warnings": ["The last build fell back."]}},
                "assets": 460_000,
                "components": {
                    "stocklib": {"version": "0.3.1"},
                    "dragon": {"present": true, "version": "0.9", "capabilities": ["stock-carry", "auto-lod"]},
                    "blackbird": {"entry": {"version": "0.5.2"}},
                    "others": [{"id": "ultrasound", "version": "1.0"}, {"id": "extra", "version": ""}]
                }
            }),
            |_| true,
        );
        let r = rows(&Inputs { status: &status, helper_installed: true, index_exists: true, refreshing: false, registry: &[], apex_version: "0.4.4" });
        assert_eq!((r[1].state, r[1].status.as_str()), (State::Ok, "0.3.1 · 460,000 assets"));
        assert_eq!(r[2].status, "0.9 · stock-carry, auto-lod");
        assert!(r[2].detail.ends_with("The last build fell back."));
        assert_eq!(r[3].status, "0.5.2");
        assert_eq!(r[4].status, "StockLibrary plugin");
        assert_eq!((r[5].name.as_str(), r[5].status.as_str()), ("Ultrasound", "1.0"));
        assert_eq!((r[6].name.as_str(), r[6].status.as_str()), ("extra", "installed"));
        assert_eq!(pill(&status), "Use directly is on");
    }

    #[test]
    fn ap_data_39_the_registry_stands_in_for_what_the_helper_has_not_said() {
        let status = StockStatus::unknown("", "");
        let registry = [registered("dragon", "0.9", true, &["auto-lod"]), registered("blackbird", "0.5", true, &[]), registered("ultrasound", "1.0", true, &[])];
        let r = rows(&Inputs { status: &status, helper_installed: true, index_exists: true, refreshing: false, registry: &registry, apex_version: "1" });
        assert_eq!((r[2].state, r[2].status.as_str()), (State::Ok, "0.9 · auto-lod"));
        assert_eq!(r[2].detail, "Previews show the auto LODs Dragon makes.");
        assert_eq!(r[3].status, "0.5");
        assert_eq!(r[5].status, "1.0");
        let stale = [registered("dragon", "0.8", false, &[])];
        let r = rows(&Inputs { status: &status, helper_installed: true, index_exists: true, refreshing: false, registry: &stale, apex_version: "1" });
        assert_eq!((r[2].state, r[2].status.as_str()), (State::Warn, "0.8 · entry out of date"));
    }
}
