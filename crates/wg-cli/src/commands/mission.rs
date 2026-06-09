//! Implementation of the `workgraph mission` command family.

use anyhow::{Context, anyhow, bail};
use tokio::fs;
use wg_mission::{Mission, MissionMilestoneInput, MissionMutationService, MissionStatus};
use wg_types::LedgerEntry;

use crate::app::AppContext;
use crate::args::KeyValueInput;
use crate::output::{MissionCreateOutcome, MissionCreateOutput, MissionLifecycleOutput};
use crate::util::slug::slugify;

/// Parsed arguments for `workgraph mission create`.
#[derive(Debug, Clone)]
pub struct MissionCreateArgs {
    /// Human-readable mission title.
    pub title: String,
    /// Durable mission objective stored as the markdown body.
    pub objective: String,
    /// Optional explicit mission identifier.
    pub id: Option<String>,
    /// Whether to preview without persisting.
    pub dry_run: bool,
}

/// Creates a new draft mission.
///
/// # Errors
///
/// Returns an error when the mission payload is invalid, an existing mission
/// conflicts with the requested payload, or persistence fails.
pub async fn create(
    app: &AppContext,
    args: MissionCreateArgs,
) -> anyhow::Result<MissionCreateOutput> {
    let mission_id = args
        .id
        .as_deref()
        .map(str::trim)
        .filter(|id| !id.is_empty())
        .map(ToOwned::to_owned)
        .unwrap_or_else(|| slugify(&args.title));
    if mission_id.is_empty() {
        bail!("mission id must not be empty; pass --id or a title that produces a valid slug");
    }

    let reference = format!("mission/{mission_id}");
    let mission_path = app.workspace().primitive_path("mission", &mission_id);
    let path = mission_path.as_path().display().to_string();

    if fs::try_exists(mission_path.as_path())
        .await
        .context("failed to inspect existing mission path")?
    {
        let existing = wg_mission::load_mission(app.workspace(), &mission_id)
            .await
            .with_context(|| format!("failed to read existing mission '{reference}'"))?;
        if existing.title == args.title
            && existing.objective == args.objective
            && existing.status == MissionStatus::Draft
        {
            return Ok(MissionCreateOutput {
                outcome: MissionCreateOutcome::Noop,
                reference,
                path,
                mission: existing,
                ledger_entry: None,
            });
        }

        return Err(anyhow!(
            "mission '{reference}' already exists with different data"
        ));
    }

    if args.dry_run {
        return Ok(MissionCreateOutput {
            outcome: MissionCreateOutcome::DryRun,
            reference,
            path,
            mission: Mission {
                id: mission_id,
                title: args.title,
                status: MissionStatus::Draft,
                objective: args.objective,
                milestones: Vec::new(),
                thread_ids: Vec::new(),
                run_ids: Vec::new(),
                approved_at: None,
                started_at: None,
                validated_at: None,
                completed_at: None,
            },
            ledger_entry: None,
        });
    }

    let mission = mutation_service(app)
        .await?
        .create_mission(&mission_id, &args.title, &args.objective)
        .await
        .with_context(|| format!("failed to create mission '{mission_id}'"))?;
    let ledger_entry = latest_mission_ledger_entry(app, &mission.id).await?;

    Ok(MissionCreateOutput {
        outcome: MissionCreateOutcome::Created,
        reference,
        path,
        mission,
        ledger_entry: Some(ledger_entry),
    })
}

/// Plans a mission with declared milestones, auto-creating milestone threads.
///
/// # Errors
///
/// Returns an error when milestone definitions are invalid or the lifecycle
/// transition fails.
pub async fn plan(
    app: &AppContext,
    mission_id: &str,
    milestones: &[KeyValueInput],
) -> anyhow::Result<MissionLifecycleOutput> {
    if milestones.is_empty() {
        bail!(
            "mission plan requires at least one --milestone <milestone-id>=<title>; for example --milestone scoping=\"Scoping\""
        );
    }

    let milestone_inputs = milestones
        .iter()
        .map(|milestone| MissionMilestoneInput {
            id: milestone.key.clone(),
            title: milestone.value.clone(),
            description: None,
        })
        .collect();
    let mission = mutation_service(app)
        .await?
        .plan_mission(mission_id, milestone_inputs)
        .await
        .with_context(|| format!("failed to plan mission '{mission_id}'"))?;
    lifecycle_output(app, "Planned", mission).await
}

/// Approves a planned mission.
///
/// # Errors
///
/// Returns an error when the lifecycle transition fails.
pub async fn approve(app: &AppContext, mission_id: &str) -> anyhow::Result<MissionLifecycleOutput> {
    let mission = mutation_service(app)
        .await?
        .approve_mission(mission_id)
        .await
        .with_context(|| format!("failed to approve mission '{mission_id}'"))?;
    lifecycle_output(app, "Approved", mission).await
}

/// Starts an approved mission.
///
/// # Errors
///
/// Returns an error when the lifecycle transition fails.
pub async fn start(app: &AppContext, mission_id: &str) -> anyhow::Result<MissionLifecycleOutput> {
    let mission = mutation_service(app)
        .await?
        .start_mission(mission_id)
        .await
        .with_context(|| format!("failed to start mission '{mission_id}'"))?;
    lifecycle_output(app, "Started", mission).await
}

/// Marks a mission as validating completion readiness.
///
/// # Errors
///
/// Returns an error when the lifecycle transition fails.
pub async fn validate(
    app: &AppContext,
    mission_id: &str,
) -> anyhow::Result<MissionLifecycleOutput> {
    let mission = mutation_service(app)
        .await?
        .validate_mission(mission_id)
        .await
        .with_context(|| format!("failed to validate mission '{mission_id}'"))?;
    lifecycle_output(app, "Validating", mission).await
}

/// Completes a validating mission once every child thread is done.
///
/// # Errors
///
/// Returns an error when child threads remain incomplete or the lifecycle
/// transition fails.
pub async fn complete(
    app: &AppContext,
    mission_id: &str,
) -> anyhow::Result<MissionLifecycleOutput> {
    let mission = mutation_service(app)
        .await?
        .complete_mission(mission_id)
        .await
        .with_context(|| format!("failed to complete mission '{mission_id}'"))?;
    lifecycle_output(app, "Completed", mission).await
}

/// Cancels a mission from any non-terminal lifecycle status.
///
/// # Errors
///
/// Returns an error when the lifecycle transition fails.
pub async fn cancel(app: &AppContext, mission_id: &str) -> anyhow::Result<MissionLifecycleOutput> {
    let mission = mutation_service(app)
        .await?
        .cancel_mission(mission_id)
        .await
        .with_context(|| format!("failed to cancel mission '{mission_id}'"))?;
    lifecycle_output(app, "Cancelled", mission).await
}

async fn mutation_service(app: &AppContext) -> anyhow::Result<MissionMutationService<'_>> {
    let actor = app.effective_actor_id().await?;
    Ok(MissionMutationService::new(app.workspace()).with_actor(actor))
}

async fn lifecycle_output(
    app: &AppContext,
    action: &str,
    mission: Mission,
) -> anyhow::Result<MissionLifecycleOutput> {
    let progress = wg_mission::mission_progress(app.workspace(), &mission.id)
        .await
        .with_context(|| format!("failed to compute progress for mission '{}'", mission.id))?;
    Ok(MissionLifecycleOutput {
        action: action.to_owned(),
        mission,
        progress,
    })
}

async fn latest_mission_ledger_entry(
    app: &AppContext,
    mission_id: &str,
) -> anyhow::Result<LedgerEntry> {
    let entries = app.read_ledger_entries().await?;
    entries
        .into_iter()
        .rev()
        .find(|entry| entry.primitive_type == "mission" && entry.primitive_id == mission_id)
        .with_context(|| format!("failed to locate ledger entry for mission '{mission_id}'"))
}
