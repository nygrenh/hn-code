//! The production UI across supported widths, text scales and themes.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use std::path::PathBuf;

use client_present::Wording;
use client_state::re_exports::{DeviceId, MasterId, ProfileId, SessionId};
use client_state::view::{IntentFailure, ProfileParams, ProfileView, ProviderView, Q};
use iced::advanced::widget::Id;
use iced::{Event, Rectangle, Size, mouse};

use crate::app::layers::{ChoiceEntry, ChoiceMsg, ChoiceState, Choices};
use crate::app::{App, Confirmation, Message, NameEdit, Severity};
use crate::connection::{AddForm, ConnMsg, DeviceName, DeviceWizard, RemoveAsk};
use crate::files::{FilesMsg, Place};
use crate::model::Model;
use crate::palette::PaletteMsg;
use crate::persist::UiState;
use crate::profiles::ProfilesMsg;
use crate::projects::wizard::{Wait, WizardMsg};
use crate::projects::{CatalogMsg, DialogMsg};
use crate::settings::{CODE_FONT, SettingsMsg, ThemeMode, UI_FONT};
use crate::theme::Pal;
use crate::ui::{BODY_ID, FOOTER_ID, HEADER_ID, PANEL_ID};

use super::harness::{Harness, Measure, overlaps, positive, software_renderer, within, write_png};

mod inline;
mod live;
mod walk;

const SIZES: [(u16, u16); 3] = [(360, 640), (800, 600), (1280, 820)];
const SCALES: [f32; 2] = [1.0, 1.5];

#[derive(Clone, Copy)]
enum Surface {
    Main,
    Offline,
    Palette,
    Settings,
    Masters,
    Connection,
    Device,
    RenameDevice,
    RevokeDevice,
    RemoveMaster,
    ProjectList,
    RenameProject,
    NewSession,
    FolderPicker,
    Defaults,
    Environment,
    EnvironmentReview,
    Files,
    SessionSettings,
    Profiles,
    NewProfile,
    EditProfile,
    ReplaceKey,
    ModelServer,
    Setup,
    SetupFailed,
    Choices,
    Confirmation,
    Sidebar,
    SessionMenu,
    SessionRename,
    DeleteSession,
    Resend,
    QueueEdit,
    ApprovalEditor,
    Activity,
    Delivery,
    Work,
    ComingSoon,
    DiscardFailedDraft,
    Undo,
    SettingsUndo,
    CloseDirtyForm,
    LocalRecovery,
}

const SURFACES: [(&str, Surface); 44] = [
    ("main", Surface::Main),
    ("offline", Surface::Offline),
    ("palette", Surface::Palette),
    ("settings", Surface::Settings),
    ("masters", Surface::Masters),
    ("connection", Surface::Connection),
    ("device", Surface::Device),
    ("rename-device", Surface::RenameDevice),
    ("revoke-device", Surface::RevokeDevice),
    ("remove-master", Surface::RemoveMaster),
    ("projects", Surface::ProjectList),
    ("rename-project", Surface::RenameProject),
    ("new-session", Surface::NewSession),
    ("folder-picker", Surface::FolderPicker),
    ("defaults", Surface::Defaults),
    ("environment", Surface::Environment),
    ("environment-review", Surface::EnvironmentReview),
    ("files", Surface::Files),
    ("session-settings", Surface::SessionSettings),
    ("profiles", Surface::Profiles),
    ("new-profile", Surface::NewProfile),
    ("edit-profile", Surface::EditProfile),
    ("replace-key", Surface::ReplaceKey),
    ("model-server", Surface::ModelServer),
    ("setup", Surface::Setup),
    ("setup-failed", Surface::SetupFailed),
    ("choices", Surface::Choices),
    ("confirmation", Surface::Confirmation),
    ("sidebar", Surface::Sidebar),
    ("session-menu", Surface::SessionMenu),
    ("session-rename", Surface::SessionRename),
    ("delete-session", Surface::DeleteSession),
    ("resend", Surface::Resend),
    ("queue-edit", Surface::QueueEdit),
    ("approval-editor", Surface::ApprovalEditor),
    ("activity", Surface::Activity),
    ("delivery", Surface::Delivery),
    ("live-work", Surface::Work),
    ("coming-soon", Surface::ComingSoon),
    ("discard-failed-draft", Surface::DiscardFailedDraft),
    ("undo", Surface::Undo),
    ("settings-undo", Surface::SettingsUndo),
    ("close-dirty-form", Surface::CloseDirtyForm),
    ("local-recovery", Surface::LocalRecovery),
];

fn settings(scale: f32, dark: bool) -> UiState {
    let mut state = UiState::default();
    state.settings.reduce_motion = true;
    state.settings.theme = if dark {
        ThemeMode::Dark
    } else {
        ThemeMode::Light
    };
    state.settings.ui_font = UI_FONT * scale;
    state.settings.code_font = CODE_FONT * scale;
    state
}

fn fixture(
    surface: Surface,
    size: Size,
    scale: f32,
    dark: bool,
    offline: (&Model, Q<SessionId>),
) -> App {
    if matches!(surface, Surface::Delivery | Surface::DiscardFailedDraft) {
        let (model, session) = offline;
        let mut app = App::new(model.clone(), settings(scale, dark), dark, None);
        app.viewport = size;
        app.active = Some(session);
        live::delivery(&mut app);
        // The expected rows are read from the top of the transcript.
        app.scroll.place(0.0);
        if matches!(surface, Surface::DiscardFailedDraft) {
            let draft = app
                .model
                .failed_drafts(session)
                .next()
                .expect("failed send")
                .intent;
            drop(app.update(Message::DiscardDraft { session, draft }));
        }
        return app;
    }
    let mut model = crate::demo::model().expect("demo snapshots");
    let master = MasterId::from_bytes([7; 32]);
    let project = model.list.projects.first_mut().expect("demo project");
    project.name = "Long horizontal title 👩‍🔬 e\u{301} 路徑 שלום ".repeat(5);
    project.repo_path = format!("/workspace/{}", "nested_path_".repeat(14));
    let project = project.id;
    model.list.sessions.first_mut().expect("demo session").title =
        "A session with its full title still available 👩‍🔬 e\u{301} 漢字 שלום ".repeat(5);
    if let Some(blank) = model.list.sessions.get_mut(1) {
        blank.title = "  \t  ".into();
    }

    let state = settings(scale, dark);
    let mut app = App::new(model, state, dark, None);
    crate::demo::show_sample(&mut app);
    app.viewport = size;
    let device = Q::new(master, DeviceId::from_bytes([8; 32]));
    let phase = if matches!(surface, Surface::Offline) {
        client_state::view::MasterPhase::Disconnected
    } else {
        client_state::view::MasterPhase::Ready
    };
    app.connection.masters.push(crate::connection::MasterEntry {
        id: master,
        label: "Design workstation · 聊天".into(),
        endpoints: vec!["127.0.0.1:12345".into()],
        auto_connect: true,
        state: client_runtime::re_exports::MasterState::Active,
        last_ready: None,
        phase,
        device: Some(client_state::view::DeviceView {
            id: *device.id(),
            name: "Work laptop".into(),
        }),
    });
    match surface {
        Surface::Main | Surface::Delivery | Surface::DiscardFailedDraft => {}
        Surface::ComingSoon => live::show(&mut app, crate::dock::Pane::Changes),
        Surface::Offline => {
            app.link = crate::app::Link::Down(crate::app::LinkDown::Stopped);
            app.report(crate::app::Event::request(
                IntentFailure::NotConnected,
                None,
                None,
                Some(master),
            ));
        }
        Surface::Palette => drop(app.update(Message::Palette(PaletteMsg::Toggle))),
        Surface::Settings => drop(app.update(Message::Settings(SettingsMsg::Toggle))),
        Surface::Undo | Surface::SettingsUndo => {
            app.workbench.save_current();
            drop(app.update(crate::app::CommandId::DeleteLayout(0).press()));
            if matches!(surface, Surface::SettingsUndo) {
                drop(app.update(Message::Settings(SettingsMsg::Toggle)));
            }
        }
        Surface::CloseDirtyForm => {
            let mut edit = NameEdit::new(project, "Work".into());
            edit.name = "Unsubmitted project name".into();
            app.layers.set_project_rename(Some(edit));
            drop(app.update(Message::CloseRequested(iced::window::Id::unique())));
        }
        Surface::LocalRecovery => {
            let session = app.active.expect("demo session");
            let id = app
                .workspace
                .allocate_recovery_id()
                .expect("local recovery identity");
            app.workspace
                .recovered_messages
                .push(crate::persist::RecoveredMessage {
                    id,
                    session,
                    text: "Restore the message from a previous launch".into(),
                });
            live::show(&mut app, crate::dock::Pane::Conversation);
        }
        Surface::Masters => drop(app.update(Message::Connection(ConnMsg::Open))),
        Surface::Connection => app.layers.set_connect_form(Some(AddForm::default())),
        Surface::Device => app.layers.set_device(Some(DeviceWizard::new(Some(master)))),
        Surface::RenameDevice => {
            app.layers
                .set_device_rename(Some(DeviceName::new(device, "Work laptop".into(), false)))
        }
        Surface::RevokeDevice => app.layers.set_revoke_device(Some(device)),
        Surface::RemoveMaster => app.layers.set_remove_master(Some(RemoveAsk {
            master,
            revoke: false,
        })),
        Surface::ProjectList => {
            drop(app.update(Message::Catalog(CatalogMsg::Dialog(DialogMsg::Open))))
        }
        Surface::RenameProject => app
            .layers
            .set_project_rename(Some(NameEdit::new(project, "Work".into()))),
        Surface::SessionSettings => {
            let session = app.active.expect("demo session");
            drop(app.wizard_msg(WizardMsg::Open(session)));
            app.layers.wizard_mut().expect("settings form").existing = Some(Vec::new());
            drop(app.wizard_msg(WizardMsg::Wait(Wait::Seconds)));
            drop(app.wizard_msg(WizardMsg::WaitSeconds("invalid".into())));
        }
        Surface::NewSession => {
            drop(app.update(Message::NewSession(crate::new_session::NewSessionMsg::Open)));
            app.new_session_folder(crate::folder_pick::Picked {
                path: "/workspace/web".into(),
                name: "web".into(),
                head: Some("main".into()),
            });
        }
        Surface::FolderPicker => {
            let mut picker = crate::folder_pick::FolderPicker::new(
                crate::folder_pick::FolderTarget::NewSession,
                true,
                "~/Code".into(),
            );
            let repo = |head: &str| {
                Some(crate::folder_pick::Repo {
                    head: Some(head.into()),
                })
            };
            picker.shown = crate::folder_pick::Shown::Listed(crate::folder_pick::Listing {
                path: "~/Code".into(),
                repo: None,
                top: None,
                entries: vec![
                    crate::folder_pick::Entry {
                        name: "web".into(),
                        path: "/home/me/Code/web".into(),
                        repo: repo("main"),
                    },
                    crate::folder_pick::Entry {
                        name: "notes".into(),
                        path: "/home/me/Code/notes".into(),
                        repo: None,
                    },
                ],
            });
            app.layers.set_folder_picker(Some(picker));
        }
        Surface::Defaults => {
            drop(app.update(Message::Defaults(crate::defaults::DefaultsMsg::Open)))
        }
        Surface::Environment | Surface::EnvironmentReview => {
            let project = app.model.list.projects[0].id;
            let mut pages = crate::demo::environment::pages(project).expect("sample pages");
            let page =
                pages.swap_remove(usize::from(matches!(surface, Surface::EnvironmentReview)));
            app.layers.set_environment(Some(page));
        }
        Surface::Files => {
            let session = app.active.expect("demo session");
            let open = FilesMsg::Open(session, Place::Folder);
            drop(app.update(Message::Files(open)));
        }
        Surface::Profiles => drop(app.update(Message::Profiles(ProfilesMsg::Open))),
        Surface::NewProfile | Surface::EditProfile | Surface::ReplaceKey => {
            let profile = ProfileId::from_bytes([9; 16]);
            app.catalog
                .offers
                .entry(master)
                .or_default()
                .profiles
                .push(ProfileView {
                    id: Q::new(master, profile),
                    name: "Local model".into(),
                    model: "mock-model".into(),
                    provider: ProviderView::OpenAi,
                    base_url: None,
                    server: client_state::re_exports::ServerAddress::of_url("http://localhost:1")
                        .expect("server"),
                    params: ProfileParams::default(),
                    has_secret: true,
                    revision: 1,
                });
            drop(app.update(Message::Profiles(ProfilesMsg::Open)));
            let owner = app.layers.profile_owner().expect("profiles layer");
            let action = match surface {
                Surface::EditProfile => ProfilesMsg::EditStart(owner, master, profile),
                Surface::ReplaceKey => ProfilesMsg::RekeyFrom(owner, master, profile),
                _ => ProfilesMsg::Add(owner),
            };
            drop(app.update(Message::Profiles(action)));
        }
        Surface::ModelServer => {
            let server = crate::tests::catalog::model_servers::server();
            let offers = app.catalog.offers.entry(master).or_default();
            offers.servers = vec![server.clone()];
            drop(app.update(Message::Profiles(ProfilesMsg::Open)));
            let owner = app.layers.focus_key().expect("profile list");
            drop(
                app.update(Message::ModelServer(crate::model_servers::ServerMsg::Open(
                    owner,
                    master,
                    server.address,
                ))),
            );
        }
        Surface::Setup | Surface::SetupFailed => {
            let spec = crate::launch::Spec {
                profile: None,
                project: crate::launch::Project::Folder {
                    name: "web".into(),
                    path: "/workspace/web".into(),
                },
                model: crate::launch::Model::Saved,
            };
            let mut launch = crate::launch::Launch::new(master, spec);
            if matches!(surface, Surface::SetupFailed) {
                launch.failure = Some(IntentFailure::Timeout);
            } else {
                launch.asked = Some(client_state::view::IntentId::new(1));
            }
            app.setup = crate::setup::Setup {
                master: Some(master),
                folder: Some(crate::folder_pick::Picked {
                    path: "/workspace/web".into(),
                    name: "web".into(),
                    head: Some("main".into()),
                }),
                launch: Some(launch),
                ..crate::setup::Setup::default()
            };
        }
        Surface::Choices => app.layers.set_choices(Some(Choices::new(
            "More actions",
            vec![
                ChoiceEntry {
                    label: "Unavailable while disconnected".into(),
                    state: ChoiceState::Disabled(Wording::label("Connect first")),
                },
                ChoiceEntry {
                    label: "Waiting for the server".into(),
                    state: ChoiceState::Pending,
                },
                ChoiceEntry {
                    label: "Keep sidebar visible".into(),
                    state: ChoiceState::Enabled(Message::Noop),
                },
            ],
            2,
        ))),
        Surface::Confirmation => {
            app.layers.set_connect_form(Some(AddForm::default()));
            app.layers.set_confirmation(Some(Confirmation::Discard));
        }
        Surface::Sidebar => app.layers.set_sidebar(true),
        Surface::SessionMenu | Surface::SessionRename | Surface::DeleteSession => {
            let session = app.active.expect("demo session");
            app.layers.set_sidebar(true);
            match surface {
                Surface::SessionMenu => app.layers.set_session_menu(Some(session)),
                Surface::SessionRename => {
                    app.layers
                        .set_session_rename(Some(crate::app::NameEdit::new(
                            session,
                            "A new title".into(),
                        )))
                }
                Surface::DeleteSession => app.layers.set_delete_session(Some(session)),
                _ => {}
            }
        }
        Surface::Resend => {
            let session = app.active.expect("demo session");
            let turn = app
                .model
                .transcript(session)
                .expect("demo transcript")
                .active_turns()
                .next()
                .expect("demo turn")
                .id;
            drop(app.update(Message::Catalog(CatalogMsg::EditStart(session, turn))));
            app.workbench
                .toggle_maximize(crate::dock::Pane::Conversation);
        }
        Surface::QueueEdit => inline::queue_edit(&mut app),
        Surface::ApprovalEditor => inline::approval_editor(&mut app),
        Surface::Activity => live::activity(&mut app),
        Surface::Work => live::work(&mut app),
    }
    app
}

fn verify(measure: &Measure, view: Rectangle, name: &str) {
    for (bounds, bar) in &measure.bars {
        let actions = bar
            .actions
            .iter()
            .chain(bar.trigger.iter())
            .copied()
            .collect::<Vec<_>>();
        assert_eq!(bar.actions.len() + bar.hidden, bar.total, "{name}");
        assert_eq!(bar.natural_actions.len(), bar.total, "{name}");
        assert_eq!(bar.trigger.is_some(), bar.hidden > 0, "{name}");
        for (observed, natural) in bar.actions.iter().zip(&bar.natural_actions) {
            assert!(
                observed.width + 0.1 >= *natural,
                "{name}: action changed intrinsic width"
            );
        }
        if let Some(trigger) = bar.trigger {
            assert!(
                trigger.width + 0.1 >= bar.natural_trigger,
                "{name}: overflow trigger clipped"
            );
        }
        for (index, action) in actions.iter().copied().enumerate() {
            assert!(positive(action), "{name}: zero-sized action {action:?}");
            assert!(within(action, *bounds), "{name}: action outside bar");
            assert!(
                action.x >= view.x && action.x + action.width <= view.width + 0.1,
                "{name}: action outside horizontal viewport"
            );
            assert!(
                !overlaps(action, bar.lead),
                "{name}: action and label overlap"
            );
            assert!(
                actions
                    .iter()
                    .skip(index + 1)
                    .all(|other| !overlaps(action, *other)),
                "{name}: overlapping actions"
            );
        }
    }
    if let Some(panel) = measure.containers.get(&Id::new(PANEL_ID)) {
        let header = measure.containers[&Id::new(HEADER_ID)];
        let (body, _) = measure.scrolling[&Id::new(BODY_ID)];
        assert!(
            within(*panel, view) && within(header, *panel) && within(body, *panel),
            "{name}: modal outside viewport"
        );
        assert!(
            !overlaps(header, body),
            "{name}: header overlaps modal body"
        );
        if let Some(footer) = measure.containers.get(&Id::new(FOOTER_ID)) {
            assert!(within(*footer, *panel), "{name}: footer outside modal");
            assert!(
                !overlaps(*footer, body),
                "{name}: footer overlaps modal body"
            );
        }
    }
    for dock in &measure.docks {
        assert!(within(dock.bounds, view), "{name}: dock outside viewport");
        let rectangles: Vec<_> = dock
            .panes
            .iter()
            .chain(dock.tabs.iter())
            .filter_map(|(_, bounds)| positive(*bounds).then_some(*bounds))
            .collect();
        let represented = dock
            .panes
            .iter()
            .filter(|(pane, bounds)| positive(**bounds) || positive(dock.tabs[*pane]))
            .count();
        assert_eq!(represented, dock.expected, "{name}: a pane was lost");
        for (index, bounds) in rectangles.iter().copied().enumerate() {
            assert!(
                within(bounds, dock.bounds),
                "{name}: pane or tab outside dock"
            );
            assert!(
                rectangles
                    .iter()
                    .skip(index + 1)
                    .all(|other| !overlaps(bounds, *other)),
                "{name}: dock overlap"
            );
        }
    }
}

fn transcript_scope(surface: Surface) -> Option<Id> {
    matches!(surface, Surface::Delivery | Surface::Work)
        .then(|| Id::new(crate::conversation::LIST_ID))
}

fn verify_live(surface: Surface, probe: &Measure, view: Rectangle, case: &str) {
    let scope = transcript_scope(surface);
    let labels = || {
        probe
            .text_regions(view, scope.as_ref())
            .map(|(_, text)| text)
    };
    let visible = |prefix: &str| labels().any(|text| text.starts_with(prefix));
    let prefixes: &[&str] = match surface {
        Surface::Activity => &[
            "Review files",
            "Approve",
            "Work was interrupted",
            "Some actions may already have taken effect",
        ],
        Surface::Delivery => &[
            "Message preview",
            "Message waiting to retry",
            "Delivery is unconfirmed",
            "Copy message",
        ],
        Surface::Work => &[
            "Waiting for the model, 2 ahead",
            "served by claude-fallback",
            "Some actions may already have taken effect",
            "Cleanup was incomplete",
        ],
        Surface::ApprovalEditor => &["Reason for the model", "Don't allow", "Cancel"],
        _ => return,
    };
    for prefix in prefixes {
        assert!(
            visible(prefix),
            "{case}: missing visible text {prefix:?} in {:?}",
            labels().collect::<Vec<_>>()
        );
    }
    if matches!(surface, Surface::Delivery) {
        assert!(
            probe
                .scrolling
                .contains_key(&Id::new(crate::conversation::LIST_ID)),
            "{case}: delivery needs to be inside the transcript"
        );
        assert_eq!(
            labels()
                .filter(|text| text.starts_with("First offline message"))
                .count(),
            1,
            "{case}: one draft suppresses its matching provisional preview only",
        );
        assert_eq!(
            labels()
                .filter(|text| text.starts_with("Delivery is unconfirmed"))
                .count(),
            1,
            "{case}: same-intent recovery appears once",
        );
    }
}

fn activity_bar(probe: &Measure, view: Rectangle) -> &crate::ui::BarMeasure {
    let (approve, _) = probe
        .text_regions(view, None)
        .find(|(_, text)| *text == "Approve")
        .expect("visible approval action");
    probe
        .bars
        .iter()
        .find_map(|(bounds, bar)| within(approve, *bounds).then_some(bar))
        .expect("approval ActionBar")
}

fn activity_controls(
    harness: &mut Harness<'_>,
    probe: &Measure,
    view: Rectangle,
    pal: Pal,
    case: &str,
) -> Option<Message> {
    let bar = activity_bar(probe, view);
    let attribution = "Remote check on Remote";
    if !probe
        .text_regions(view, None)
        .any(|(_, text)| text == attribution)
    {
        assert!(
            positive(bar.lead),
            "{case}: no title target for the attribution tooltip"
        );
        let position = bar.lead.center();
        let cursor = mouse::Cursor::Available(position);
        drop(harness.send(
            &[Event::Mouse(mouse::Event::CursorMoved { position })],
            cursor,
        ));
        harness.record_frame(pal, cursor);
        assert!(
            harness
                .measure()
                .text_regions(view, None)
                .any(|(_, text)| text == attribution),
            "{case}: hover must reveal the full qualified session title"
        );
    }
    if probe
        .text_regions(view, None)
        .any(|(_, text)| text == "Deny")
    {
        return None;
    }
    let Some(trigger) = bar.trigger else {
        panic!("{case}: approval actions must remain reachable through overflow");
    };
    let mut messages = harness.send(
        &[
            Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)),
            Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)),
        ],
        mouse::Cursor::Available(trigger.center()),
    );
    assert!(
        matches!(messages.as_slice(), [Message::Choices(ChoiceMsg::Open(_))]),
        "{case}: approval overflow must open its choices layer"
    );
    messages.pop()
}

fn live_paint_sample(surface: Surface) -> Option<&'static str> {
    match surface {
        Surface::Activity => Some("Review files"),
        Surface::Delivery => Some("Delivery is unconfirmed"),
        Surface::Work => Some("Waiting for the model, 2 ahead"),
        _ => None,
    }
}

#[expect(
    clippy::cast_sign_loss,
    reason = "the text bounds were verified inside the raster viewport"
)]
fn verify_live_paint(
    pixmap: &tiny_skia::Pixmap,
    probe: &Measure,
    view: Rectangle,
    prefix: &str,
    surface: Surface,
    dark: bool,
    case: &str,
) {
    let scope = transcript_scope(surface);
    let (bounds, _) = probe
        .text_regions(view, scope.as_ref())
        .find(|(_, text)| text.starts_with(prefix))
        .unwrap_or_else(|| panic!("{case}: no raster bounds for {prefix:?}"));
    let x_range = bounds.x.ceil() as u32..(bounds.x + bounds.width).floor() as u32;
    let y_range = bounds.y.ceil() as u32..(bounds.y + bounds.height).floor() as u32;
    let brightness = |pixel: tiny_skia::PremultipliedColorU8| {
        u16::from(pixel.red()) + u16::from(pixel.green()) + u16::from(pixel.blue())
    };
    // The upper-left edge of the text bounds samples the card behind the glyphs.
    let background = brightness(
        pixmap
            .pixel(x_range.start, y_range.start)
            .expect("text in viewport"),
    );
    let pixels = y_range
        .flat_map(|y| x_range.clone().filter_map(move |x| pixmap.pixel(x, y)))
        .map(brightness)
        .filter(|&value| {
            let contrast = if dark {
                value.saturating_sub(background)
            } else {
                background.saturating_sub(value)
            };
            contrast >= 135
        })
        .take(12)
        .count();
    assert_eq!(
        pixels, 12,
        "{case}: {prefix:?} did not paint within {bounds:?}"
    );
}

#[expect(
    clippy::cast_sign_loss,
    reason = "the header was verified inside the raster viewport"
)]
fn verify_modal_paint(pixmap: &tiny_skia::Pixmap, header: Rectangle, pal: Pal, case: &str) {
    // The title occupies the left side of the header, away from the close icon.
    let x_range = header.x.ceil() as u32..(header.x + header.width / 2.0).floor() as u32;
    let y_range = header.y.ceil() as u32..(header.y + header.height).floor() as u32;
    let surface = pal.surface.into_rgba8();
    let text = pal.text.into_rgba8();
    let mut surface_pixels = 0;
    let mut title_pixels = 0;
    for y in y_range {
        for x in x_range.clone() {
            if let Some(pixel) = pixmap.pixel(x, y) {
                let rgb = [pixel.red(), pixel.green(), pixel.blue()];
                // Software raster output can differ by a few channel levels.
                surface_pixels += usize::from(
                    rgb.iter()
                        .zip(surface)
                        .all(|(&color, target)| color.abs_diff(target) <= 4),
                );
                title_pixels += usize::from(
                    rgb.iter()
                        .zip(text)
                        .all(|(&color, target)| color.abs_diff(target) <= 16),
                );
            }
        }
    }
    assert!(surface_pixels >= 64, "{case}: modal panel did not paint");
    assert!(title_pixels >= 20, "{case}: modal title did not paint");
}

#[tokio::test]
async fn production_render_matrix() {
    let offline = live::offline().await;
    let offline = (
        offline.model.as_ref(),
        offline.active.expect("offline session"),
    );
    let output = std::env::var_os("HN_CODE_RENDER_PNG_DIR").map(PathBuf::from);
    let mut renderer = software_renderer();
    for (width, height) in SIZES {
        let size = Size::new(f32::from(width), f32::from(height));
        let viewport = Rectangle::with_size(size);
        for scale in SCALES {
            for dark in [false, true] {
                for (name, surface) in SURFACES {
                    let mut app = fixture(surface, size, scale, dark, offline);
                    let mut harness = Harness::with_renderer(app.view(), width, height, renderer);
                    let probe = harness.measure();
                    let case = format!(
                        "{name}-{width}x{height}-{scale}-{}",
                        if dark { "dark" } else { "light" }
                    );
                    if matches!(
                        surface,
                        Surface::Main
                            | Surface::Offline
                            | Surface::Activity
                            | Surface::Delivery
                            | Surface::Work
                            | Surface::ComingSoon
                            | Surface::Undo
                            | Surface::LocalRecovery
                    ) {
                        assert!(
                            !probe.docks.is_empty(),
                            "{case}: missing production dock probe"
                        );
                    } else if matches!(surface, Surface::Setup | Surface::SetupFailed) {
                        let title = client_present::setup_title().headline;
                        assert!(
                            probe.text().any(|text| text == title),
                            "{case}: missing setup screen"
                        );
                        assert!(probe.docks.is_empty(), "{case}: dock behind setup");
                    } else {
                        assert!(
                            app.layers.top().is_some(),
                            "{case}: missing production layer"
                        );
                        if matches!(
                            surface,
                            Surface::Sidebar
                                | Surface::SessionMenu
                                | Surface::SessionRename
                                | Surface::DeleteSession
                                | Surface::Resend
                                | Surface::QueueEdit
                                | Surface::ApprovalEditor
                        ) {
                            assert!(
                                !probe.bars.is_empty() || probe.text().next().is_some(),
                                "{case}: missing inline content"
                            );
                        } else {
                            assert!(
                                probe.containers.contains_key(&Id::new(PANEL_ID)),
                                "{case}: missing production modal probe"
                            );
                        }
                    }
                    verify(&probe, viewport, &case);
                    if matches!(surface, Surface::ComingSoon) {
                        let wording = crate::dock::Pane::Changes.coming_soon().unwrap();
                        assert!(
                            probe
                                .text_regions(viewport, None)
                                .any(|(_, text)| text == wording)
                        );
                    }
                    if matches!(
                        surface,
                        Surface::SessionSettings
                            | Surface::EditProfile
                            | Surface::ReplaceKey
                            | Surface::ModelServer
                            | Surface::RenameDevice
                    ) {
                        let footer = probe.containers[&Id::new(FOOTER_ID)];
                        for label in ["Cancel", "Save"] {
                            assert!(
                                probe.text_regions(viewport, None).any(|(bounds, text)| {
                                    text == label && within(bounds, footer)
                                }),
                                "{case}: missing {label} in form footer"
                            );
                        }
                    }
                    if matches!(surface, Surface::NewSession) {
                        let footer = probe.containers[&Id::new(FOOTER_ID)];
                        for label in ["Cancel", "Start session"] {
                            assert!(
                                probe.text_regions(viewport, None).any(|(bounds, text)| {
                                    text == label && within(bounds, footer)
                                }),
                                "{case}: missing {label} in the new-session footer"
                            );
                        }
                    }
                    if matches!(surface, Surface::Undo | Surface::SettingsUndo) {
                        let footer = probe.containers.get(&Id::new(FOOTER_ID));
                        assert!(
                            probe.text_regions(viewport, None).any(|(bounds, text)| {
                                text == "Undo"
                                    && (matches!(surface, Surface::Undo)
                                        || footer.is_some_and(|footer| within(bounds, *footer)))
                            }),
                            "{case}: Undo action is unreachable"
                        );
                    }
                    verify_live(surface, &probe, viewport, &case);
                    let pal = Pal::new(dark);
                    let animated_modal = matches!(surface, Surface::Settings | Surface::Palette);
                    let live_paint = live_paint_sample(surface);
                    if animated_modal || live_paint.is_some() || output.is_some() {
                        let pixmap = harness.draw(pal, mouse::Cursor::Unavailable);
                        if let Some(directory) = &output {
                            write_png(&pixmap, directory, &case);
                        }
                        if let Some(prefix) = live_paint {
                            verify_live_paint(
                                &pixmap, &probe, viewport, prefix, surface, dark, &case,
                            );
                        }
                        if animated_modal {
                            verify_modal_paint(
                                &pixmap,
                                probe.containers[&Id::new(HEADER_ID)],
                                pal,
                                &case,
                            );
                        }
                    } else {
                        harness.record_frame(pal, mouse::Cursor::Unavailable);
                    }
                    let overflow = matches!(surface, Surface::Activity)
                        .then(|| activity_controls(&mut harness, &probe, viewport, pal, &case))
                        .flatten();
                    renderer = harness.into_renderer();
                    if let Some(message) = overflow {
                        drop(app.update(message));
                        let mut menu = Harness::with_renderer(app.view(), width, height, renderer);
                        assert!(
                            menu.measure()
                                .text_regions(viewport, None)
                                .any(|(_, text)| text == "Deny"),
                            "{case}: missing Deny in approval overflow"
                        );
                        renderer = menu.renderer;
                    }
                }
            }
        }
    }
}
