//! Wording for first-run setup, the new-session screen and folder choices.
use crate::prelude::*;

use std::borrow::Cow;

use client_state::view::ProviderKind;

fn owned(headline: String) -> Wording {
    Wording {
        headline: Cow::Owned(headline),
        detail: None,
        next: None,
    }
}

/// The first screen.
pub fn setup_title() -> Wording {
    Wording::label("Let's get you coding")
        .with_detail("A model and a project. Everything else has a sensible default.")
}

/// Heading of the model part of Setup.
pub const fn model_heading() -> Wording {
    Wording::label("Model")
}

/// Heading of the project part of Setup and the new-session screen.
pub const fn project_heading() -> Wording {
    Wording::label("Project")
}

/// Setup while no master answers yet; `label` names the master being reached.
pub fn setup_waiting(label: Option<&str>) -> Wording {
    match label {
        Some(label) => owned(format!("Connecting to {label}")),
        None => Wording::label("Starting hn-code on this computer"),
    }
    .with_detail("This takes a few seconds.")
}

/// The detection is running.
pub fn looking_for_server(here: bool) -> Wording {
    Wording::label(if here {
        "Looking for a model server on this computer"
    } else {
        "Looking for a model server next to the master"
    })
}

/// A server answered; `here` is whether it runs on this computer.
pub fn server_found(name: &str, here: bool) -> Wording {
    owned(format!(
        "Found {name} running on {}",
        if here {
            "this computer"
        } else {
            "the master's computer"
        }
    ))
}

/// The found server rejects requests without a key.
pub fn server_needs_key(name: &str) -> Wording {
    owned(format!("{name} needs its API key"))
}

/// The chosen model answered the check.
pub fn model_connected(model: &str) -> Wording {
    owned(format!("Connected. Using {model}"))
}

/// No server answered.
pub fn no_server_found() -> Wording {
    Wording::label("No model server found").with_detail(
        "Start your local server and it appears here. You can also use an online service.",
    )
}

/// Leaves the found server for another service.
pub const fn use_something_else() -> Wording {
    Wording::label("Use something else")
}

/// Goes back to the found server.
pub const fn use_found_server() -> Wording {
    Wording::label("Use the server on this computer")
}

/// Opens the model list of a found server.
pub const fn change_model() -> Wording {
    Wording::label("Change model")
}

/// Looks for a server again.
pub const fn look_again() -> Wording {
    Wording::label("Look again")
}

/// A service Setup offers, with its explanation.
pub fn service(kind: ProviderKind) -> Wording {
    match kind {
        ProviderKind::OpenRouter => {
            Wording::label("OpenRouter").with_detail("Many models from many makers behind one key.")
        }
        ProviderKind::OpenAi => Wording::label("OpenAI or compatible")
            .with_detail("OpenAI itself, or any server that speaks the same API."),
        ProviderKind::Unknown(_) => Wording::label("Unknown provider"),
    }
}

/// The key field of a service.
pub fn key_help(kind: ProviderKind) -> Wording {
    match kind {
        ProviderKind::OpenRouter => Wording::label("OpenRouter API key")
            .with_detail("Stored on the master and never shown again."),
        _ => Wording::label("API key").with_detail(
            "Stored on the master and never shown again. Leave it empty if the server needs none.",
        ),
    }
}

/// The key was typed for a found server and is being checked.
pub const fn checking_key() -> Wording {
    Wording::label("Checking the key")
}

/// The found server refused the key.
pub fn key_refused() -> Wording {
    Wording::label("That key was not accepted").with_detail("Check that you copied the whole key.")
}

/// Heading of the model id field.
pub fn model_id_label() -> Wording {
    Wording::label("Model id").with_detail("The exact name the service uses, as it lists it.")
}

/// Heading of the server address field.
pub fn address_label() -> Wording {
    Wording::label("Server address")
        .with_detail("Leave it empty for OpenAI. Another server needs its address.")
}

/// The call to action of Setup.
pub const fn start_coding() -> Wording {
    Wording::label("Start coding")
}

/// Why Setup cannot start yet.
pub const fn start_blocked(reason: StartBlock) -> Wording {
    Wording::label(match reason {
        StartBlock::NoMaster => "Waiting for the master",
        StartBlock::NoModel => "Connect a model first",
        StartBlock::NoKey => "Enter the API key first",
        StartBlock::NoModelId => "Enter the model id first",
        StartBlock::NoProject => "Choose a project first",
        StartBlock::Working => "Setting up",
    })
}

/// What is missing before a session can start.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum StartBlock {
    /// No master is ready.
    NoMaster,
    /// No model was chosen.
    NoModel,
    /// A service that needs a key has none.
    NoKey,
    /// A service needs the id of its model.
    NoModelId,
    /// No project folder was chosen.
    NoProject,
    /// A start is already running.
    Working,
}

/// A step of the first start.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum LaunchStep {
    /// Saving the model profile.
    Profile,
    /// Storing its key.
    Key,
    /// Registering the project folder.
    Project,
    /// Saving the defaults that point at the model.
    Defaults,
    /// Creating the session.
    Session,
}

/// What a running start is doing.
pub const fn launch_progress(step: LaunchStep) -> Wording {
    Wording::label(match step {
        LaunchStep::Profile => "Saving your model",
        LaunchStep::Key => "Storing your key",
        LaunchStep::Project => "Opening the project",
        LaunchStep::Defaults => "Saving your defaults",
        LaunchStep::Session => "Starting the session",
    })
}

/// A step failed.
pub const fn launch_failed(step: LaunchStep) -> Wording {
    Wording::label(match step {
        LaunchStep::Profile => "Your model could not be saved",
        LaunchStep::Key => "Your key could not be stored",
        LaunchStep::Project => "The project could not be opened",
        LaunchStep::Defaults => "Your defaults could not be saved",
        LaunchStep::Session => "The session could not be started",
    })
}

/// The new-session screen.
pub const fn new_session_title() -> Wording {
    Wording::label("New session")
}

/// The call to action of the new-session screen.
pub const fn start_session() -> Wording {
    Wording::label("Start session")
}

/// Opens the folder browser.
pub const fn choose_folder() -> Wording {
    Wording::label("Choose a folder")
}

/// Opens the folder browser while a folder is already shown.
pub const fn choose_another_folder() -> Wording {
    Wording::label("Another folder")
}

/// Heading of the model override.
pub const fn session_model_heading() -> Wording {
    Wording::label("Model for this session")
}

/// The model that new sessions use when none is chosen.
pub const fn saved_model() -> Wording {
    Wording::label("The saved default")
}

/// The folder browser.
pub const fn folder_picker_title() -> Wording {
    Wording::label("Open a project")
}

/// A fact about a folder in the browser: Git and where it stands.
pub fn folder_fact(head: Option<&str>) -> String {
    match head {
        Some(head) => format!("Git · {head}"),
        None => "Git".to_owned(),
    }
}

/// The browser cannot list folders of another computer.
pub fn folder_remote() -> Wording {
    Wording::label("Folders on another computer cannot be listed here")
        .with_detail("Type the full path of the folder on that computer.")
}

/// The action that picks the folder.
pub fn open_folder(name: &str) -> Wording {
    owned(format!("Open {name}"))
}
