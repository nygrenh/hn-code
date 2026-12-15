//! Why a folder cannot be a project, and what to do about it.
use crate::prelude::*;

use client_state::view::FolderProblem;

/// What is wrong with a folder offered as a project, and the fix.
pub fn folder_problem(problem: FolderProblem) -> Wording {
    match problem {
        FolderProblem::Missing => Wording::label("That folder does not exist")
            .with_detail("Check the path. It is looked up on the computer the master runs on."),
        FolderProblem::NotFolder => Wording::label("That path is a file, not a folder")
            .with_detail("Choose the folder that holds your project."),
        FolderProblem::NotRepository => Wording::label("That folder is not a Git repository")
            .with_detail("Run `git init` in it, then add it again."),
        FolderProblem::InsideRepository => Wording::label("That folder is inside a Git repository")
            .with_detail("Choose the repository's top folder instead. Do not run `git init` here."),
        FolderProblem::InsideDataDir => Wording::label("That folder is inside hn-code's own data")
            .with_detail("Choose a folder elsewhere; hn-code keeps its files there."),
        FolderProblem::Denied => Wording::label("hn-code is not allowed to read that folder")
            .with_detail("Check its permissions for the user that runs the master."),
    }
}
