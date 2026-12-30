use std::mem::take;
use std::sync::Arc;

use crate::review::{save_projects, take_id};
use crate::{Effect, GitJob, GitOutput, JobId, Project, ProjectId, Source, State, Work};

pub const OFFLINE: &str = "Couldn't reach ";

// the server is out of reach, and may be back later
pub fn about_host(text: &str) -> bool {
    text.starts_with(OFFLINE)
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum RemoteCheck {
    #[default]
    Idle,
    // `add`: ends as Added when the test has passed
    Testing {
        job_id: JobId,
        source: Source,
        add: bool,
    },
    Tested(Source),
    // for the window to open, which first keeps what is typed in the review that closes
    Added(Source),
    Failed(Source, Arc<str>),
}

pub(crate) fn check(state: &mut State, source: Source, add: bool) -> Vec<Effect> {
    if matches!(state.remote_check, RemoteCheck::Testing { .. }) {
        return Vec::new();
    }

    let job_id = JobId(take_id(state));
    let path = source.address();
    state.remote_check = RemoteCheck::Testing {
        job_id,
        source,
        add,
    };
    vec![Effect::Git(job_id, GitJob::TestRepo { path })]
}

pub(crate) fn checked(state: &mut State, result: Result<GitOutput, String>) -> Vec<Effect> {
    let RemoteCheck::Testing { source, add, .. } = take(&mut state.remote_check) else {
        return Vec::new();
    };
    let repo = match result {
        Ok(GitOutput::Repo(repo)) => repo,
        Ok(_) => {
            state.remote_check = RemoteCheck::Failed(source, "git: unexpected output".into());
            return Vec::new();
        }
        Err(text) => {
            state.remote_check = RemoteCheck::Failed(source, text.into());
            return Vec::new();
        }
    };
    if !add {
        state.remote_check = RemoteCheck::Tested(source);
        return Vec::new();
    }

    // the server's absolute path, so a repository that is listed already is found
    let source = Source::from_address(&repo.path).unwrap_or(source);
    state.remote_check = RemoteCheck::Added(source);
    Vec::new()
}

pub(crate) fn remove(state: &mut State, project_id: ProjectId) -> Vec<Effect> {
    let writes = state.projects.iter().any(|project| {
        project.project_id == project_id && matches!(project.work, Work::Running { .. })
    });
    if writes || state.active_project_id == Some(project_id) {
        return Vec::new();
    }

    let projects: Vec<Project> = state
        .projects
        .iter()
        .filter(|project| project.project_id != project_id)
        .cloned()
        .collect();
    state.projects = projects.into();
    vec![save_projects(state)]
}
