use crate::{
    catalog,
    error::{AppError, AppResult},
    evidence::{OperationEvidenceContext, PersistedEvidenceOperation},
    models::{
        AppSettings, CatalogSource, CatalogSourceSummary, OperationEvent, ProjectSummary,
        ProjectTemplateSnapshot,
    },
    redaction::redact,
};
use rusqlite::{params, Connection, OptionalExtension};
use std::{path::Path, sync::Mutex};

const SCHEMA_VERSION: i64 = 9;

fn column_exists(connection: &Connection, table: &str, column: &str) -> AppResult<bool> {
    let mut statement = connection.prepare(&format!("PRAGMA table_info({table})"))?;
    let columns = statement.query_map([], |row| row.get::<_, String>(1))?;
    for name in columns {
        if name? == column {
            return Ok(true);
        }
    }
    Ok(false)
}

fn migrate(connection: &mut Connection) -> AppResult<()> {
    let version =
        connection.pragma_query_value(None, "user_version", |row| row.get::<_, i64>(0))?;
    if version > SCHEMA_VERSION {
        return Err(AppError::Invalid(format!(
            "Database schema {version} is newer than this app supports ({SCHEMA_VERSION})."
        )));
    }
    if version == SCHEMA_VERSION {
        return Ok(());
    }

    let transaction = connection.transaction()?;
    transaction.execute_batch(
        "
        CREATE TABLE IF NOT EXISTS projects (
            id TEXT PRIMARY KEY,
            name TEXT NOT NULL,
            path TEXT NOT NULL UNIQUE,
            environment TEXT,
            template_id TEXT,
            revision TEXT,
            last_operation TEXT,
            state TEXT NOT NULL DEFAULT 'ready'
        );
        CREATE TABLE IF NOT EXISTS catalog_sources (
            id TEXT PRIMARY KEY,
            label TEXT NOT NULL,
            url TEXT NOT NULL UNIQUE,
            trusted INTEGER NOT NULL DEFAULT 0,
            pinned_revision TEXT,
            accepted_catalog_json TEXT
        );
        CREATE TABLE IF NOT EXISTS project_templates (
            project_path TEXT PRIMARY KEY REFERENCES projects(path) ON DELETE CASCADE,
            snapshot_json TEXT NOT NULL
        );
        CREATE TABLE IF NOT EXISTS operation_history (
            id TEXT PRIMARY KEY,
            project_path TEXT NOT NULL,
            kind TEXT NOT NULL,
            state TEXT NOT NULL,
            started_at TEXT NOT NULL,
            completed_at TEXT,
            summary TEXT,
            outcome_json TEXT,
            context_json TEXT,
            interrupted INTEGER NOT NULL DEFAULT 0
        );
        CREATE TABLE IF NOT EXISTS application_adoptions (
            binding TEXT PRIMARY KEY NOT NULL,
            operation TEXT NOT NULL,
            before_sha256 TEXT,
            projected_sha256 TEXT,
            CHECK ((before_sha256 IS NULL) = (projected_sha256 IS NULL))
        );
        CREATE TABLE IF NOT EXISTS application_ownership_receipts (
            record_id INTEGER PRIMARY KEY,
            operation TEXT UNIQUE NOT NULL,
            binding TEXT NOT NULL,
            document TEXT NOT NULL
        );
        CREATE INDEX IF NOT EXISTS application_ownership_receipts_binding
            ON application_ownership_receipts (binding, record_id);
        CREATE TABLE IF NOT EXISTS wizard_drafts (
            project_key TEXT PRIMARY KEY,
            values_json TEXT NOT NULL,
            updated_at TEXT NOT NULL
        );
        CREATE TABLE IF NOT EXISTS requirement_snapshots (
            id TEXT PRIMARY KEY,
            project_path TEXT NOT NULL,
            action TEXT NOT NULL,
            recorded_at TEXT NOT NULL,
            snapshot_json TEXT NOT NULL
        );
        CREATE TABLE IF NOT EXISTS app_settings (
            id INTEGER PRIMARY KEY CHECK (id = 1),
            values_json TEXT NOT NULL,
            updated_at TEXT NOT NULL
        );
        ",
    )?;
    if !column_exists(&transaction, "catalog_sources", "accepted_catalog_json")? {
        transaction.execute(
            "ALTER TABLE catalog_sources ADD COLUMN accepted_catalog_json TEXT",
            [],
        )?;
    }
    if !column_exists(&transaction, "operation_history", "outcome_json")? {
        transaction.execute(
            "ALTER TABLE operation_history ADD COLUMN outcome_json TEXT",
            [],
        )?;
    }
    if !column_exists(&transaction, "operation_history", "context_json")? {
        transaction.execute(
            "ALTER TABLE operation_history ADD COLUMN context_json TEXT",
            [],
        )?;
    }
    if !column_exists(&transaction, "operation_history", "interrupted")? {
        transaction.execute(
            "ALTER TABLE operation_history ADD COLUMN interrupted INTEGER NOT NULL DEFAULT 0",
            [],
        )?;
    }
    if !column_exists(&transaction, "projects", "selection_revision")? {
        transaction.execute(
            "ALTER TABLE projects ADD COLUMN selection_revision INTEGER NOT NULL DEFAULT 0",
            [],
        )?;
    }
    if !column_exists(&transaction, "projects", "original_source_revision")? {
        transaction.execute(
            "ALTER TABLE projects ADD COLUMN original_source_revision TEXT",
            [],
        )?;
    }
    if !column_exists(&transaction, "projects", "installed_template_version")? {
        transaction.execute(
            "ALTER TABLE projects ADD COLUMN installed_template_version TEXT",
            [],
        )?;
    }
    transaction.execute_batch(
        "CREATE TRIGGER IF NOT EXISTS project_selection_changed
           AFTER UPDATE OF environment, template_id, revision ON projects
           WHEN OLD.environment IS NOT NEW.environment OR OLD.template_id IS NOT NEW.template_id
             OR OLD.revision IS NOT NEW.revision
           BEGIN
             UPDATE projects SET selection_revision = selection_revision + 1 WHERE path = NEW.path;
           END;
         CREATE TRIGGER IF NOT EXISTS project_source_inserted
           AFTER INSERT ON project_templates
           BEGIN
             UPDATE projects SET selection_revision = selection_revision + 1 WHERE path = NEW.project_path;
           END;
         CREATE TRIGGER IF NOT EXISTS project_source_changed
           AFTER UPDATE OF snapshot_json ON project_templates WHEN OLD.snapshot_json IS NOT NEW.snapshot_json
           BEGIN
             UPDATE projects SET selection_revision = selection_revision + 1 WHERE path = NEW.project_path;
           END;",
    )?;
    transaction.pragma_update(None, "user_version", SCHEMA_VERSION)?;
    transaction.commit()?;
    Ok(())
}

fn recover_interrupted_operations(connection: &mut Connection) -> AppResult<()> {
    let handoff_outcome = serde_json::to_string(&crate::models::OperationOutcome {
        resource_state: "unchanged".into(),
        summary: "The app closed before the terminal handoff reported completion. Deployment was not observed.".into(),
        guidance: "Check whether a terminal opened. Retry only the handoff if needed; do not prepare or deploy automatically.".into(),
        retryable: true,
    })?;
    let timestamp = crate::timestamp::now();
    let outcome = serde_json::to_string(&crate::models::OperationOutcome {
        resource_state: "possiblyModified".into(),
        summary: "The app closed before this operation reported completion.".into(),
        guidance: "Refresh the environment and review the retained output before retrying.".into(),
        retryable: true,
    })?;
    let transaction = connection.transaction()?;
    transaction.execute(
        "UPDATE projects
         SET state = 'attention', last_operation = ?1
         WHERE path IN (
             SELECT project_path FROM operation_history WHERE state IN ('queued', 'running') AND kind <> 'terminalHandoff'
         )",
        [&timestamp],
    )?;
    transaction.execute(
        "UPDATE operation_history
         SET state = 'failed', completed_at = ?1,
             summary = CASE WHEN kind = 'terminalHandoff' THEN 'Terminal handoff was interrupted. Deployment was not observed.' ELSE 'The app closed before this operation reported completion.' END,
             outcome_json = CASE WHEN kind = 'terminalHandoff' THEN ?3 ELSE ?2 END,
             interrupted = 1
         WHERE state IN ('queued', 'running')",
        params![timestamp, outcome, handoff_outcome],
    )?;
    transaction.commit()?;
    Ok(())
}

// No project foreign key. Removing and re-registering a project must not
// erase an unresolved checkpoint. Resolved operations fence stale reviews.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct AdoptionStatus {
    pub operation: String,
    pub before: Option<String>,
    pub projected: Option<String>,
}

pub struct Database {
    connection: Mutex<Connection>,
}

impl Database {
    pub fn open(path: &Path) -> AppResult<Self> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let mut connection = Connection::open(path)?;
        connection.execute_batch("PRAGMA journal_mode = WAL; PRAGMA foreign_keys = ON;")?;
        migrate(&mut connection)?;
        recover_interrupted_operations(&mut connection)?;
        Ok(Self {
            connection: Mutex::new(connection),
        })
    }

    fn lock(&self) -> AppResult<std::sync::MutexGuard<'_, Connection>> {
        self.connection
            .lock()
            .map_err(|_| AppError::Database(rusqlite::Error::InvalidQuery))
    }

    pub(crate) fn adoption_status(&self, binding: &str) -> AppResult<Option<AdoptionStatus>> {
        Ok(self.lock()?.query_row(
            "SELECT operation, before_sha256, projected_sha256 FROM application_adoptions WHERE binding = ?1",
            [binding],
            |row| Ok(AdoptionStatus {
                operation: row.get(0)?,
                before: row.get(1)?,
                projected: row.get(2)?,
            }),
        ).optional()?)
    }

    pub(crate) fn latest_application_ownership_receipt(
        &self,
        binding: &str,
    ) -> AppResult<Option<String>> {
        Ok(self
            .lock()?
            .query_row(
                "SELECT document FROM application_ownership_receipts
             WHERE binding=?1 ORDER BY record_id DESC LIMIT 1",
                [binding],
                |row| row.get(0),
            )
            .optional()?)
    }

    #[cfg(target_os = "linux")]
    pub(crate) fn complete_adoption(
        &self,
        binding: &str,
        operation: &str,
        document: &str,
    ) -> AppResult<bool> {
        let mut connection = self.lock()?;
        connection.pragma_update(None, "synchronous", "FULL")?;
        let tx = connection.transaction()?;
        let resolved = tx.execute(
            "UPDATE application_adoptions SET before_sha256=NULL, projected_sha256=NULL
             WHERE binding=?1 AND operation=?2 AND before_sha256 IS NOT NULL",
            params![binding, operation],
        )?;
        if resolved != 1 {
            return Ok(false);
        }
        tx.execute(
            "INSERT INTO application_ownership_receipts (operation, binding, document)
             VALUES (?1, ?2, ?3)",
            params![operation, binding, document],
        )?;
        tx.commit()?;
        Ok(true)
    }

    #[cfg(target_os = "linux")]
    pub(crate) fn begin_adoption(
        &self,
        binding: &str,
        previous: Option<&str>,
        operation: &str,
        before: &str,
        projected: &str,
    ) -> AppResult<bool> {
        let connection = self.lock()?;
        // Commit the intent to the WAL before entering the synchronous host.
        connection.pragma_update(None, "synchronous", "FULL")?;
        let changed = match previous {
            None => connection.execute(
                "INSERT INTO application_adoptions (binding, operation, before_sha256, projected_sha256)
                 VALUES (?1, ?2, ?3, ?4) ON CONFLICT(binding) DO NOTHING",
                params![binding,operation,before,projected],
            )?,
            Some(old) => connection.execute(
                "UPDATE application_adoptions SET operation=?2, before_sha256=?3, projected_sha256=?4
                 WHERE binding=?1 AND operation=?5 AND before_sha256 IS NULL",
                params![binding,operation,before,projected,old],
            )?,
        };
        Ok(changed == 1)
    }

    #[cfg(target_os = "linux")]
    pub(crate) fn resolve_adoption(&self, binding: &str, operation: &str) -> AppResult<bool> {
        Ok(self.lock()?.execute(
            "UPDATE application_adoptions SET before_sha256=NULL, projected_sha256=NULL
             WHERE binding=?1 AND operation=?2 AND before_sha256 IS NOT NULL",
            params![binding, operation],
        )? == 1)
    }

    #[cfg(target_os = "linux")]
    pub(crate) fn resolve_inspected_adoption(
        &self,
        binding: &str,
        operation: &str,
        before: &str,
        projected: &str,
    ) -> AppResult<bool> {
        Ok(self.lock()?.execute(
            "UPDATE application_adoptions SET before_sha256=NULL, projected_sha256=NULL
             WHERE binding=?1 AND operation=?2 AND before_sha256=?3 AND projected_sha256=?4",
            params![binding, operation, before, projected],
        )? == 1)
    }

    pub fn projects(&self) -> AppResult<Vec<ProjectSummary>> {
        let connection = self.lock()?;
        let mut statement = connection.prepare(
            "SELECT id, name, path, environment, template_id, revision, last_operation, state
             FROM projects ORDER BY COALESCE(last_operation, '') DESC",
        )?;
        let rows = statement.query_map([], |row| {
            Ok(ProjectSummary {
                id: row.get(0)?,
                name: row.get(1)?,
                path: row.get(2)?,
                environment: row.get(3)?,
                template_id: row.get(4)?,
                revision: row.get(5)?,
                last_operation: row.get(6)?,
                state: row.get(7)?,
            })
        })?;
        rows.collect::<Result<Vec<_>, _>>().map_err(AppError::from)
    }

    pub fn project_by_path(&self, path: &str) -> AppResult<Option<ProjectSummary>> {
        let canonical = std::fs::canonicalize(path).ok();
        let matches = self
            .projects()?
            .into_iter()
            .filter(|project| {
                project.path == path
                    || canonical.as_ref().is_some_and(|canonical| {
                        std::fs::canonicalize(&project.path).ok().as_ref() == Some(canonical)
                    })
            })
            .collect::<Vec<_>>();
        if matches.len() > 1 {
            return Err(AppError::Invalid("Multiple registered projects resolve to this folder. Resolve duplicate registrations before continuing.".into()));
        }
        Ok(matches.into_iter().next())
    }

    fn stored_project_path(&self, path: &str) -> AppResult<String> {
        Ok(self
            .project_by_path(path)?
            .map(|project| project.path)
            .unwrap_or_else(|| path.into()))
    }

    pub fn upsert_project(&self, project: &ProjectSummary) -> AppResult<()> {
        self.lock()?.execute(
            "INSERT INTO projects (id, name, path, environment, template_id, revision, last_operation, state)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
             ON CONFLICT(path) DO UPDATE SET
                name=excluded.name, environment=excluded.environment,
                template_id=excluded.template_id, revision=excluded.revision,
                last_operation=excluded.last_operation, state=excluded.state",
            params![
                project.id,
                project.name,
                project.path,
                project.environment,
                project.template_id,
                project.revision,
                project.last_operation,
                project.state
            ],
        )?;
        Ok(())
    }

    pub fn set_project_environment(&self, project_path: &str, environment: &str) -> AppResult<()> {
        let project_path = self.stored_project_path(project_path)?;
        self.lock()?.execute(
            "UPDATE projects SET environment = ?1 WHERE path = ?2",
            params![environment, project_path],
        )?;
        Ok(())
    }

    pub(crate) fn note_project_environment_edit(&self, project_path: &str) -> AppResult<()> {
        let project_path = self.stored_project_path(project_path)?;
        self.lock()?.execute(
            "UPDATE projects SET selection_revision = selection_revision + 1 WHERE path = ?1",
            [project_path],
        )?;
        Ok(())
    }

    pub fn save_project_template(
        &self,
        project: &ProjectSummary,
        snapshot: &ProjectTemplateSnapshot,
    ) -> AppResult<()> {
        snapshot.validate_binding(project.template_id.as_deref(), project.revision.as_deref())?;
        self.lock()?.execute(
            "INSERT INTO project_templates (project_path, snapshot_json) VALUES (?1, ?2)
             ON CONFLICT(project_path) DO UPDATE SET snapshot_json=excluded.snapshot_json",
            params![project.path, serde_json::to_string(snapshot)?],
        )?;
        Ok(())
    }

    pub(crate) fn record_pilot_upgrade(
        &self,
        original: &ProjectSummary,
        selection_revision: i64,
        installed: &ProjectTemplateSnapshot,
        original_pin: &str,
        version: &str,
    ) -> AppResult<()> {
        installed.validate_binding(Some(&installed.entry.id), Some(&installed.entry.commit))?;
        let mut connection = self.lock()?;
        let transaction = connection.transaction()?;
        if transaction.execute(
            "UPDATE projects SET template_id=?1, revision=?2,
             original_source_revision=COALESCE(original_source_revision, ?3), installed_template_version=?4
             WHERE path=?5 AND id=?6 AND selection_revision=?7",
            params![installed.entry.id, installed.entry.commit, original_pin, version, original.path, original.id, selection_revision],
        )? != 1 {
            return Err(AppError::Invalid("The project registration changed during the upgrade.".into()));
        }
        transaction.execute(
            "INSERT INTO project_templates (project_path, snapshot_json) VALUES (?1, ?2)
             ON CONFLICT(project_path) DO UPDATE SET snapshot_json=excluded.snapshot_json",
            params![original.path, serde_json::to_string(installed)?],
        )?;
        transaction.commit()?;
        Ok(())
    }

    #[cfg(test)]
    pub(crate) fn pilot_upgrade_provenance(
        &self,
        project_path: &str,
    ) -> AppResult<(String, String)> {
        Ok(self.lock()?.query_row(
            "SELECT original_source_revision, installed_template_version FROM projects WHERE path=?1",
            [project_path],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )?)
    }

    pub fn project_template(
        &self,
        project_path: &str,
    ) -> AppResult<Option<ProjectTemplateSnapshot>> {
        let project_path = self.stored_project_path(project_path)?;
        self.project_template_exact(&project_path)
    }

    /// The caller must first match a registered stored path. Never canonicalize
    /// renderer-supplied paths while resolving requirement metadata.
    pub(crate) fn project_template_exact(
        &self,
        project_path: &str,
    ) -> AppResult<Option<ProjectTemplateSnapshot>> {
        let row: Option<(Option<String>, Option<String>, String)> = self
            .lock()?
            .query_row(
                "SELECT p.template_id, p.revision, t.snapshot_json FROM project_templates t
             JOIN projects p ON p.path=t.project_path WHERE p.path=?1",
                [project_path],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .optional()?;
        let Some((template_id, revision, json)) = row else {
            return Ok(None);
        };
        if json.len() > 650_000 {
            return Err(AppError::Invalid(
                "Saved template contract exceeds its size limit.".into(),
            ));
        }
        let snapshot: ProjectTemplateSnapshot = serde_json::from_str(&json).map_err(|_| {
            AppError::Invalid(
                "Saved template contract is invalid. Inspect the source again.".into(),
            )
        })?;
        snapshot.validate_binding(template_id.as_deref(), revision.as_deref())?;
        if snapshot.entry.id.starts_with("external-") {
            catalog::validate_external_entry_snapshot(&snapshot.entry).map_err(|_| {
                AppError::Invalid(
                    "Saved external template contract lacks verified sidecar provenance. Review the catalog again."
                        .into(),
                )
            })?;
        }
        Ok(Some(snapshot))
    }

    pub fn save_catalog_source(&self, source: &CatalogSource) -> AppResult<()> {
        let accepted_catalog = source
            .accepted_catalog
            .as_ref()
            .map(serde_json::to_string)
            .transpose()?;
        let mut connection = self.lock()?;
        let transaction = connection.transaction()?;
        transaction.execute(
            "DELETE FROM catalog_sources WHERE url = ?1 AND id != ?2",
            params![source.url, source.id],
        )?;
        transaction.execute(
            "INSERT INTO catalog_sources (id, label, url, trusted, pinned_revision, accepted_catalog_json)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)
             ON CONFLICT(id) DO UPDATE SET label=excluded.label, url=excluded.url,
             trusted=excluded.trusted,
             pinned_revision=excluded.pinned_revision, accepted_catalog_json=excluded.accepted_catalog_json",
            params![
                source.id,
                source.label,
                source.url,
                source.trusted,
                source.pinned_revision,
                accepted_catalog
            ],
        )?;
        transaction.commit()?;
        Ok(())
    }

    pub fn catalog_sources(&self) -> AppResult<Vec<CatalogSourceSummary>> {
        let connection = self.lock()?;
        let mut statement = connection.prepare(
            "SELECT id, label, url, trusted FROM catalog_sources
             WHERE accepted_catalog_json IS NOT NULL
             ORDER BY label COLLATE NOCASE, id",
        )?;
        let rows = statement.query_map([], |row| {
            Ok(CatalogSourceSummary {
                id: row.get(0)?,
                label: row.get(1)?,
                url: row.get(2)?,
                requires_review: !row.get::<_, bool>(3)?,
            })
        })?;
        rows.collect::<Result<Vec<_>, _>>().map_err(AppError::from)
    }

    pub fn remove_catalog_source(&self, id: &str) -> AppResult<()> {
        let removed = self
            .lock()?
            .execute("DELETE FROM catalog_sources WHERE id = ?1", [id])?;
        if removed == 0 {
            return Err(AppError::Invalid(format!(
                "Catalog source is not registered: {id}"
            )));
        }
        Ok(())
    }

    pub fn refresh_project_template(
        &self,
        project_path: &str,
    ) -> AppResult<ProjectTemplateSnapshot> {
        let project = self
            .project_by_path(project_path)?
            .ok_or_else(|| AppError::Invalid("The project is not registered.".into()))?;
        let id = project
            .template_id
            .as_deref()
            .filter(|id| id.starts_with("external-"))
            .ok_or_else(|| {
                AppError::Invalid(
                    "Only external catalog project contracts can be refreshed here.".into(),
                )
            })?;
        let entry = self.accepted_catalog_entry(id)?.filter(|entry| project.revision.as_deref() == Some(entry.commit.as_str())).ok_or_else(|| AppError::Invalid("Review and accept a catalog containing this exact template ID and revision in Settings first.".into()))?;
        catalog::validate_external_entry_snapshot(&entry)?;
        let snapshot = ProjectTemplateSnapshot::new(entry)?;
        self.save_project_template(&project, &snapshot)?;
        Ok(snapshot)
    }

    pub fn accepted_catalogs(&self) -> AppResult<Vec<crate::models::Catalog>> {
        let connection = self.lock()?;
        let mut statement = connection.prepare(
            "SELECT id, url, accepted_catalog_json FROM catalog_sources
             WHERE trusted = 1 AND accepted_catalog_json IS NOT NULL",
        )?;
        let rows = statement
            .query_map([], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                ))
            })?
            .collect::<Result<Vec<_>, _>>()?;
        drop(statement);

        let mut catalogs = Vec::new();
        for (id, url, value) in rows {
            if catalog::normalize_catalog_url(&url).is_err() {
                connection.execute("DELETE FROM catalog_sources WHERE id = ?1", [&id])?;
                continue;
            }
            let catalog = serde_json::from_str(&value)
                .map_err(AppError::from)
                .and_then(|catalog| {
                    catalog::validate_external_snapshot(&catalog)?;
                    Ok(catalog)
                });
            match catalog {
                Ok(catalog) => catalogs.push(catalog),
                Err(_) => {
                    connection
                        .execute("UPDATE catalog_sources SET trusted = 0 WHERE id = ?1", [id])?;
                }
            }
        }
        Ok(catalogs)
    }

    pub fn accepted_catalog_entry(
        &self,
        template_id: &str,
    ) -> AppResult<Option<crate::models::CatalogEntry>> {
        Ok(self
            .accepted_catalogs()?
            .into_iter()
            .flat_map(|catalog| catalog.entries)
            .find(|entry| entry.id == template_id))
    }

    pub fn save_draft(&self, project_key: &str, values: &serde_json::Value) -> AppResult<()> {
        self.lock()?.execute(
            "INSERT INTO wizard_drafts (project_key, values_json, updated_at)
             VALUES (?1, ?2, ?3)
             ON CONFLICT(project_key) DO UPDATE SET
             values_json=excluded.values_json, updated_at=excluded.updated_at",
            params![
                project_key,
                serde_json::to_string(values)?,
                crate::timestamp::now()
            ],
        )?;
        Ok(())
    }

    pub fn load_draft(&self, project_key: &str) -> AppResult<Option<serde_json::Value>> {
        let connection = self.lock()?;
        let value = connection
            .query_row(
                "SELECT values_json FROM wizard_drafts WHERE project_key = ?1",
                [project_key],
                |row| row.get::<_, String>(0),
            )
            .optional()?;
        let Some(value) = value else {
            return Ok(None);
        };
        match serde_json::from_str(&value) {
            Ok(value) => Ok(Some(value)),
            Err(_) => {
                connection.execute(
                    "DELETE FROM wizard_drafts WHERE project_key = ?1",
                    [project_key],
                )?;
                Ok(None)
            }
        }
    }

    pub fn app_settings(&self) -> AppResult<AppSettings> {
        let connection = self.lock()?;
        let value = connection
            .query_row(
                "SELECT values_json FROM app_settings WHERE id = 1",
                [],
                |row| row.get::<_, String>(0),
            )
            .optional()?;
        let Some(value) = value else {
            return Ok(AppSettings::default());
        };
        match serde_json::from_str(&value) {
            Ok(settings) => Ok(settings),
            Err(_) => {
                connection.execute("DELETE FROM app_settings WHERE id = 1", [])?;
                Ok(AppSettings::default())
            }
        }
    }

    pub fn save_app_settings(&self, settings: &AppSettings) -> AppResult<()> {
        self.lock()?.execute(
            "INSERT INTO app_settings (id, values_json, updated_at)
             VALUES (1, ?1, ?2)
             ON CONFLICT(id) DO UPDATE SET
             values_json=excluded.values_json, updated_at=excluded.updated_at",
            params![serde_json::to_string(settings)?, crate::timestamp::now()],
        )?;
        Ok(())
    }

    pub fn clear_local_data(&self) -> AppResult<()> {
        let mut connection = self.lock()?;
        connection.pragma_update(None, "secure_delete", "ON")?;
        let transaction = connection.transaction()?;
        transaction.execute_batch(
            "
            DELETE FROM operation_history;
            DELETE FROM requirement_snapshots;
            DELETE FROM projects;
            DELETE FROM catalog_sources;
            DELETE FROM wizard_drafts;
            DELETE FROM app_settings;
            ",
        )?;
        transaction.commit()?;
        connection.execute_batch("PRAGMA wal_checkpoint(TRUNCATE); VACUUM;")?;
        Ok(())
    }

    #[cfg(test)]
    pub fn record_operation(&self, event: &OperationEvent, project_path: &str) -> AppResult<()> {
        self.record_operation_with_context(event, project_path, None)
    }

    /// An execution intent audit, not a receipt of success or permission proof.
    /// Store the complete effective arrays alongside their native digest.
    pub fn save_requirement_snapshot(
        &self,
        id: &str,
        project_path: &str,
        action: &str,
        snapshot: &crate::requirements::RequirementSnapshot,
    ) -> AppResult<()> {
        self.lock()?.execute(
            "INSERT INTO requirement_snapshots (id,project_path,action,recorded_at,snapshot_json) VALUES (?1,?2,?3,?4,?5)",
            params![id,project_path,action,crate::timestamp::now(),serde_json::to_string(snapshot)?],
        )?;
        Ok(())
    }

    pub(crate) fn operation_requirement_digest(
        &self,
        operation_id: &str,
        project_path: &str,
    ) -> AppResult<Option<String>> {
        let project_path = self.stored_project_path(project_path)?;
        Ok(self
            .lock()?
            .query_row(
                "SELECT json_extract(snapshot_json, '$.digest') FROM requirement_snapshots
                 WHERE id = ?1 AND project_path = ?2 AND action IN ('up','provision','deploy')",
                params![operation_id, project_path],
                |row| row.get(0),
            )
            .optional()?)
    }

    pub fn begin_operation(
        &self,
        operation_id: &str,
        kind: &str,
        project_path: &str,
        context: Option<&OperationEvidenceContext>,
    ) -> AppResult<()> {
        if ![
            "up",
            "provision",
            "preview",
            "deploy",
            "refresh",
            "show",
            "down",
            "validate",
            "terminalHandoff",
        ]
        .contains(&kind)
        {
            return Err(AppError::Invalid(
                "Only supported project operations are persisted.".into(),
            ));
        }
        let project_path = self.stored_project_path(project_path)?;
        let timestamp = crate::timestamp::now();
        let context_json = context.map(serde_json::to_string).transpose()?;
        let connection = self.lock()?;
        connection.execute(
            "INSERT INTO operation_history
             (id, project_path, kind, state, started_at, summary, context_json)
             VALUES (?1, ?2, ?3, 'running', ?4, 'Operation started.', ?5)",
            params![operation_id, project_path, kind, timestamp, context_json],
        )?;
        if kind != "terminalHandoff" {
            connection.execute(
                "UPDATE projects SET last_operation = ?1 WHERE path = ?2",
                params![timestamp, project_path],
            )?;
        }
        Ok(())
    }

    pub fn record_operation_with_context(
        &self,
        event: &OperationEvent,
        project_path: &str,
        context: Option<&OperationEvidenceContext>,
    ) -> AppResult<()> {
        let project_path = self.stored_project_path(project_path)?;
        if ![
            "up",
            "provision",
            "preview",
            "deploy",
            "refresh",
            "show",
            "down",
            "validate",
            "terminalHandoff",
        ]
        .contains(&event.kind.as_str())
            || !["succeeded", "failed", "cancelled"].contains(&event.state.as_str())
        {
            return Err(AppError::Invalid(
                "Only terminal supported project operations are persisted.".into(),
            ));
        }
        let message = redact(&event.message);
        let outcome_json = event
            .outcome
            .clone()
            .map(|mut outcome| {
                outcome.resource_state = redact(&outcome.resource_state);
                outcome.summary = redact(&outcome.summary);
                outcome.guidance = redact(&outcome.guidance);
                serde_json::to_string(&outcome)
            })
            .transpose()?;
        let context_json = context.map(serde_json::to_string).transpose()?;
        let mut connection = self.lock()?;
        let transaction = connection.transaction()?;
        transaction.execute(
            "INSERT INTO operation_history
             (id, project_path, kind, state, started_at, completed_at, summary, outcome_json, context_json)
             VALUES (?1, ?2, ?3, ?4, ?5, ?5, ?6, ?7, ?8)
             ON CONFLICT(id) DO UPDATE SET
             state=excluded.state, completed_at=excluded.completed_at,
             summary=excluded.summary, outcome_json=excluded.outcome_json,
             context_json=COALESCE(excluded.context_json, operation_history.context_json),
             interrupted=0",
            params![
                event.operation_id,
                project_path,
                event.kind,
                event.state,
                event.timestamp,
                message,
                outcome_json,
                context_json
            ],
        )?;
        if event.kind != "terminalHandoff" {
            transaction.execute(
                "UPDATE projects SET last_operation = ?1, state = ?2 WHERE path = ?3",
                params![
                    event.timestamp,
                    if event.state == "succeeded" {
                        "ready"
                    } else {
                        "attention"
                    },
                    project_path
                ],
            )?;
        }
        transaction.commit()?;
        Ok(())
    }

    pub(crate) fn project_selection_revision(&self, project_path: &str) -> AppResult<Option<i64>> {
        Ok(self
            .lock()?
            .query_row(
                "SELECT selection_revision FROM projects WHERE path = ?1",
                [project_path],
                |row| row.get(0),
            )
            .optional()?)
    }

    pub(crate) fn is_current_workflow_operation(
        &self,
        project_path: &str,
        operation_id: &str,
    ) -> AppResult<bool> {
        // Row order is native admission order. Completing a reserved operation
        // updates its original row, and failed or pending successors also supersede it.
        Ok(self
            .lock()?
            .query_row(
                "SELECT id = ?2 AND state = 'succeeded' AND interrupted = 0
                 FROM operation_history
                 WHERE project_path = ?1
                   AND kind IN ('up','provision','deploy','down','preview','refresh','terminalHandoff')
                 ORDER BY rowid DESC LIMIT 1",
                params![project_path, operation_id],
                |row| row.get(0),
            )
            .optional()?
            .unwrap_or(false))
    }

    pub fn evidence_operations(
        &self,
        project_path: &str,
    ) -> AppResult<Vec<PersistedEvidenceOperation>> {
        let project_path = self.stored_project_path(project_path)?;
        let connection = self.lock()?;
        let mut statement = connection.prepare(
            "SELECT id, kind, COALESCE(completed_at, started_at), context_json, interrupted
             FROM operation_history
             WHERE project_path = ?1
             ORDER BY COALESCE(completed_at, started_at) DESC
             LIMIT 100",
        )?;
        let rows = statement.query_map([project_path], |row| {
            let context_json: Option<String> = row.get(3)?;
            let interrupted: bool = row.get(4)?;
            let context = if interrupted { None } else { context_json }
                .map(|value| {
                    serde_json::from_str(&value).map_err(|error| {
                        rusqlite::Error::FromSqlConversionFailure(
                            3,
                            rusqlite::types::Type::Text,
                            Box::new(error),
                        )
                    })
                })
                .transpose()?;
            Ok(PersistedEvidenceOperation {
                id: row.get(0)?,
                kind: row.get(1)?,
                timestamp: row.get(2)?,
                context,
            })
        })?;
        rows.collect::<Result<Vec<_>, _>>().map_err(Into::into)
    }

    #[cfg(test)]
    pub fn operation_history(&self, project_path: &str) -> AppResult<Vec<OperationEvent>> {
        self.operation_history_for_environment(project_path, None)
    }

    pub fn operation_history_for_environment(
        &self,
        project_path: &str,
        environment: Option<&str>,
    ) -> AppResult<Vec<OperationEvent>> {
        let project_path = self.stored_project_path(project_path)?;
        let connection = self.lock()?;
        let mut statement = connection.prepare(
            "SELECT id, kind, state, COALESCE(completed_at, started_at), summary, outcome_json, context_json
             FROM operation_history
             WHERE project_path = ?1
             ORDER BY COALESCE(completed_at, started_at) DESC
             LIMIT 100",
        )?;
        let rows = statement.query_map([project_path], |row| {
            let state: String = row.get(2)?;
            let outcome_json: Option<String> = row.get(5)?;
            let context_json: Option<String> = row.get(6)?;
            let outcome = outcome_json
                .map(|value| {
                    serde_json::from_str(&value).map_err(|error| {
                        rusqlite::Error::FromSqlConversionFailure(
                            5,
                            rusqlite::types::Type::Text,
                            Box::new(error),
                        )
                    })
                })
                .transpose()?;
            let context = context_json
                .map(|value| {
                    serde_json::from_str::<OperationEvidenceContext>(&value).map_err(|error| {
                        rusqlite::Error::FromSqlConversionFailure(
                            6,
                            rusqlite::types::Type::Text,
                            Box::new(error),
                        )
                    })
                })
                .transpose()?;
            let environment_binding = environment.map(|expected| match context {
                Some(context) if context.environment.eq_ignore_ascii_case(expected) => "current",
                Some(_) => "other",
                None => "unbound",
            });
            Ok(OperationEvent {
                operation_id: row.get(0)?,
                kind: row.get(1)?,
                level: match state.as_str() {
                    "succeeded" => "success",
                    "failed" => "error",
                    "cancelled" => "warning",
                    _ => "info",
                }
                .into(),
                state,
                timestamp: row.get(3)?,
                stream: "system".into(),
                message: row.get(4)?,
                progress: None,
                outcome,
                environment_binding: environment_binding.map(str::to_string),
                exit_code: None,
            })
        })?;
        rows.collect::<Result<Vec<_>, _>>().map_err(AppError::from)
    }
}

#[cfg(test)]
mod tests {
    use super::{column_exists, Database, SCHEMA_VERSION};
    use crate::evidence::OperationEvidenceContext;
    use crate::models::{
        AppSettings, CatalogSource, OperationEvent, OperationOutcome, ProjectSummary,
        ThemePreference,
    };
    use rusqlite::Connection;
    use tempfile::tempdir;

    #[test]
    fn migrates_unversioned_databases_atomically() {
        let directory = tempdir().unwrap();
        let path = directory.path().join("legacy.sqlite");
        let connection = Connection::open(&path).unwrap();
        connection
            .execute_batch(
                "
                CREATE TABLE catalog_sources (
                    id TEXT PRIMARY KEY,
                    label TEXT NOT NULL,
                    url TEXT NOT NULL UNIQUE,
                    trusted INTEGER NOT NULL DEFAULT 0,
                    pinned_revision TEXT
                );
                CREATE TABLE operation_history (
                    id TEXT PRIMARY KEY,
                    project_path TEXT NOT NULL,
                    kind TEXT NOT NULL,
                    state TEXT NOT NULL,
                    started_at TEXT NOT NULL,
                    completed_at TEXT,
                    summary TEXT
                );
                ",
            )
            .unwrap();
        drop(connection);

        let database = Database::open(&path).unwrap();
        let connection = database.lock().unwrap();
        let version = connection
            .pragma_query_value(None, "user_version", |row| row.get::<_, i64>(0))
            .unwrap();
        assert_eq!(version, SCHEMA_VERSION);
        assert!(column_exists(&connection, "catalog_sources", "accepted_catalog_json").unwrap());
        assert!(column_exists(&connection, "operation_history", "outcome_json").unwrap());
        assert!(column_exists(&connection, "operation_history", "context_json").unwrap());
    }

    #[test]
    fn upgrades_v5_project_selection_without_rewriting_saved_data() {
        let directory = tempdir().unwrap();
        let path = directory.path().join("state.sqlite");
        let project_path = directory.path().display().to_string();
        let database = Database::open(&path).unwrap();
        let contract = crate::models::ProjectTemplateSnapshot::new(
            crate::catalog::entry_by_id("myworkid").unwrap(),
        )
        .unwrap();
        let project = ProjectSummary {
            id: "fixture".into(),
            name: "Fixture".into(),
            path: project_path.clone(),
            environment: Some("dev".into()),
            template_id: Some(contract.entry.id.clone()),
            revision: Some(contract.entry.commit.clone()),
            last_operation: None,
            state: "ready".into(),
        };
        database.upsert_project(&project).unwrap();
        database.save_project_template(&project, &contract).unwrap();
        database
            .lock()
            .unwrap()
            .execute_batch(
                "DROP TRIGGER project_selection_changed;
             DROP TRIGGER project_source_inserted;
             DROP TRIGGER project_source_changed;
             ALTER TABLE projects DROP COLUMN selection_revision;
             PRAGMA user_version = 5;",
            )
            .unwrap();
        drop(database);

        let database = Database::open(&path).unwrap();
        assert_eq!(
            database.project_selection_revision(&project_path).unwrap(),
            Some(0)
        );
        assert_eq!(
            database
                .project_template_exact(&project_path)
                .unwrap()
                .unwrap()
                .digest,
            contract.digest
        );
        database
            .set_project_environment(&project_path, "staging")
            .unwrap();
        database
            .set_project_environment(&project_path, "dev")
            .unwrap();
        database
            .note_project_environment_edit(&project_path)
            .unwrap();
        assert_eq!(
            database.project_selection_revision(&project_path).unwrap(),
            Some(3)
        );
    }

    #[test]
    fn requirement_audit_keeps_effective_arrays_across_reopen_and_clears_with_local_data() {
        let directory = tempdir().unwrap();
        let path = directory.path().join("state.sqlite");
        let contract = crate::models::ProjectTemplateSnapshot::new(
            crate::catalog::entry_by_id("myworkid").unwrap(),
        )
        .unwrap();
        let snapshot = crate::requirements::resolve(
            &contract,
            &Default::default(),
            "dev",
            crate::models::ExecutionTarget {
                tenant_id: None,
                subscription_id: None,
                location: None,
                resource_group: None,
            },
        )
        .unwrap();
        {
            let database = Database::open(&path).unwrap();
            database
                .save_requirement_snapshot("intent-1", "C:/Projects/test", "prepare", &snapshot)
                .unwrap();
            assert!(database
                .save_requirement_snapshot("intent-1", "C:/Projects/test", "prepare", &snapshot)
                .is_err());
        }
        let database = Database::open(&path).unwrap();
        let text: String = database
            .lock()
            .unwrap()
            .query_row(
                "SELECT snapshot_json FROM requirement_snapshots WHERE id='intent-1'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        let restored: crate::requirements::RequirementSnapshot =
            serde_json::from_str(&text).unwrap();
        assert_eq!(restored, snapshot);
        assert!(!restored.requirements.connections.is_empty());
        database.clear_local_data().unwrap();
        let count: i64 = database
            .lock()
            .unwrap()
            .query_row("SELECT COUNT(*) FROM requirement_snapshots", [], |row| {
                row.get(0)
            })
            .unwrap();
        assert_eq!(count, 0);
    }

    #[test]
    fn application_settings_default_and_persist_across_reopen() {
        let directory = tempdir().unwrap();
        let path = directory.path().join("state.sqlite");
        {
            let database = Database::open(&path).unwrap();
            assert_eq!(database.app_settings().unwrap(), AppSettings::default());
            database
                .save_app_settings(&AppSettings {
                    theme: ThemePreference::Dark,
                    navigation_expanded: false,
                })
                .unwrap();
        }

        let database = Database::open(&path).unwrap();
        assert_eq!(
            database.app_settings().unwrap(),
            AppSettings {
                theme: ThemePreference::Dark,
                navigation_expanded: false,
            }
        );
    }

    #[test]
    fn migrates_version_one_and_preserves_local_project_contract_across_reopen() {
        let directory = tempdir().unwrap();
        let path = directory.path().join("state.sqlite");
        let mut entry = crate::catalog::entry_by_id("myworkid").unwrap();
        entry.id = "local-sample".into();
        entry.commit = "local".into();
        entry.source = Some("local".into());
        let project = ProjectSummary {
            id: "sample-dev".into(),
            name: "sample".into(),
            path: format!("{}/./", directory.path().display()),
            environment: Some("dev".into()),
            template_id: Some(entry.id.clone()),
            revision: None,
            last_operation: None,
            state: "ready".into(),
        };
        {
            let database = Database::open(&path).unwrap();
            database.upsert_project(&project).unwrap();
            database
                .lock()
                .unwrap()
                .execute_batch("DROP TABLE project_templates; PRAGMA user_version=1;")
                .unwrap();
        }
        {
            let database = Database::open(&path).unwrap();
            assert!(database.project_template(&project.path).unwrap().is_none());
            let snapshot = crate::models::ProjectTemplateSnapshot::new(entry).unwrap();
            database.save_project_template(&project, &snapshot).unwrap();
            database
                .set_project_environment(
                    &std::fs::canonicalize(directory.path())
                        .unwrap()
                        .display()
                        .to_string(),
                    "prod",
                )
                .unwrap();
        }
        let database = Database::open(&path).unwrap();
        let canonical = std::fs::canonicalize(directory.path())
            .unwrap()
            .display()
            .to_string();
        let saved = database.project_template(&canonical).unwrap().unwrap();
        assert_eq!(
            database.project_by_path(&canonical).unwrap().unwrap().path,
            project.path
        );
        assert_eq!(saved.entry.id, "local-sample");
        assert!(!saved
            .entry
            .manifest
            .unwrap()
            .configuration
            .groups
            .is_empty());
        assert_eq!(
            database.projects().unwrap()[0].environment.as_deref(),
            Some("prod")
        );
        database.clear_local_data().unwrap();
        assert!(database.project_template(&project.path).unwrap().is_none());
    }

    #[test]
    fn rejects_a_snapshot_copied_to_a_different_revision_without_breaking_project_listing() {
        let directory = tempdir().unwrap();
        let database = Database::open(&directory.path().join("state.sqlite")).unwrap();
        let mut entry = crate::catalog::entry_by_id("myworkid").unwrap();
        entry.id = "github-custom".into();
        let project = ProjectSummary {
            id: "sample-dev".into(),
            name: "sample".into(),
            path: directory.path().display().to_string(),
            environment: Some("dev".into()),
            template_id: Some(entry.id.clone()),
            revision: Some(entry.commit.clone()),
            last_operation: None,
            state: "ready".into(),
        };
        database.upsert_project(&project).unwrap();
        let snapshot = crate::models::ProjectTemplateSnapshot::new(entry).unwrap();
        database.save_project_template(&project, &snapshot).unwrap();
        database
            .lock()
            .unwrap()
            .execute(
                "UPDATE projects SET revision='another-revision' WHERE path=?1",
                [&project.path],
            )
            .unwrap();
        assert!(database.project_template(&project.path).is_err());
        assert_eq!(database.projects().unwrap().len(), 1);
    }

    #[test]
    fn rejects_a_legacy_external_project_snapshot_without_sidecar_provenance() {
        let directory = tempdir().unwrap();
        let database = Database::open(&directory.path().join("state.sqlite")).unwrap();
        let mut entry = crate::catalog::entry_by_id("myworkid").unwrap();
        entry.id = "external-legacy-review.myworkid".into();
        entry.source = Some("external".into());
        entry.trusted = true;
        let project = ProjectSummary {
            id: "sample-dev".into(),
            name: "sample".into(),
            path: directory.path().display().to_string(),
            environment: Some("dev".into()),
            template_id: Some(entry.id.clone()),
            revision: Some(entry.commit.clone()),
            last_operation: None,
            state: "ready".into(),
        };
        database.upsert_project(&project).unwrap();
        let snapshot = crate::models::ProjectTemplateSnapshot::new(entry).unwrap();
        database.save_project_template(&project, &snapshot).unwrap();

        let error = database
            .project_template(&project.path)
            .unwrap_err()
            .to_string();
        assert!(error.contains("Review the catalog again"));
        let mut source = CatalogSource {
            id: "legacy-review".into(),
            label: "Legacy catalog".into(),
            url: "https://example.com/catalog.json".into(),
            trusted: true,
            pinned_revision: None,
            accepted_catalog: Some(crate::models::Catalog {
                schema_version: "1.0".into(),
                id: "legacy-review".into(),
                title: "Legacy catalog".into(),
                entries: vec![snapshot.entry.clone()],
            }),
        };
        database.save_catalog_source(&source).unwrap();
        assert!(database.accepted_catalogs().unwrap().is_empty());
        assert!(database.catalog_sources().unwrap()[0].requires_review);
        assert!(database.refresh_project_template(&project.path).is_err());
        source.accepted_catalog.as_mut().unwrap().entries[0].manifest_sha256 = Some("a".repeat(64));
        database.save_catalog_source(&source).unwrap();
        database.refresh_project_template(&project.path).unwrap();
        assert!(database.project_template(&project.path).unwrap().is_some());
        source.accepted_catalog.as_mut().unwrap().entries[0].commit = "b".repeat(40);
        database.save_catalog_source(&source).unwrap();
        assert!(database.refresh_project_template(&project.path).is_err());
    }

    #[test]
    fn catalog_sources_refresh_identity_and_can_be_removed() {
        let directory = tempdir().unwrap();
        let database = Database::open(&directory.path().join("state.sqlite")).unwrap();
        let url = "https://example.com/azd-gui.catalog.json";
        let first = CatalogSource {
            id: "first".into(),
            label: "First catalog".into(),
            url: url.into(),
            trusted: true,
            pinned_revision: None,
            accepted_catalog: None,
        };
        database.save_catalog_source(&first).unwrap();

        let second = CatalogSource {
            id: "second".into(),
            label: "Second catalog".into(),
            url: url.into(),
            trusted: true,
            pinned_revision: None,
            accepted_catalog: Some(crate::catalog::bundled_catalog().unwrap()),
        };
        database.save_catalog_source(&second).unwrap();

        let sources = database.catalog_sources().unwrap();
        assert_eq!(sources.len(), 1);
        assert_eq!(sources[0].id, second.id);
        assert_eq!(sources[0].label, second.label);
        database.remove_catalog_source(&second.id).unwrap();
        assert!(database.catalog_sources().unwrap().is_empty());
        assert!(database.remove_catalog_source(&second.id).is_err());
    }

    #[test]
    fn terminal_operation_updates_project_attention_and_persists_outcome() {
        let directory = tempdir().unwrap();
        let database = Database::open(&directory.path().join("state.sqlite")).unwrap();
        let project = ProjectSummary {
            id: "sample-dev".into(),
            name: "sample".into(),
            path: directory.path().display().to_string(),
            environment: Some("dev".into()),
            template_id: Some("sample".into()),
            revision: None,
            last_operation: None,
            state: "ready".into(),
        };
        database.upsert_project(&project).unwrap();
        database
            .set_project_environment(&project.path, "staging")
            .unwrap();
        assert_eq!(
            database.projects().unwrap()[0].environment.as_deref(),
            Some("staging")
        );
        let event = OperationEvent {
            operation_id: "operation-1".into(),
            kind: "up".into(),
            state: "failed".into(),
            timestamp: "2026-08-05T12:00:00Z".into(),
            stream: "system".into(),
            level: "error".into(),
            message: "Deployment did not complete.".into(),
            progress: Some(55),
            outcome: Some(OperationOutcome {
                resource_state: "possiblyModified".into(),
                summary: "Deployment did not complete.".into(),
                guidance: "Review output before retrying.".into(),
                retryable: true,
            }),
            environment_binding: None,
            exit_code: None,
        };

        database.record_operation(&event, &project.path).unwrap();

        let projects = database.projects().unwrap();
        assert_eq!(projects[0].state, "attention");
        assert_eq!(
            projects[0].last_operation.as_deref(),
            Some(event.timestamp.as_str())
        );
        let connection = database.lock().unwrap();
        let outcome: String = connection
            .query_row(
                "SELECT outcome_json FROM operation_history WHERE id = ?1",
                [&event.operation_id],
                |row| row.get(0),
            )
            .unwrap();
        assert!(outcome.contains("possiblyModified"));
        drop(connection);

        let history = database.operation_history(&project.path).unwrap();
        assert_eq!(history.len(), 1);
        assert_eq!(history[0].operation_id, event.operation_id);
        assert_eq!(history[0].level, "error");
        let outcome = history[0].outcome.as_ref().unwrap();
        assert_eq!(outcome.resource_state, "possiblyModified");
        assert!(outcome.retryable);
    }

    #[test]
    fn reopening_recovers_an_interrupted_operation_as_attention() {
        let directory = tempdir().unwrap();
        let path = directory.path().join("state.sqlite");
        let project = ProjectSummary {
            id: "sample-dev".into(),
            name: "sample".into(),
            path: directory.path().display().to_string(),
            environment: Some("dev".into()),
            template_id: Some("sample".into()),
            revision: None,
            last_operation: None,
            state: "ready".into(),
        };
        let context = OperationEvidenceContext {
            project_id: project.id.clone(),
            environment: "dev".into(),
            azure_cloud: Some("AzureCloud".into()),
            tenant_id: None,
            subscription_id: None,
            resource_group: None,
            template_id: "sample".into(),
            revision: None,
            contract_digest: None,
        };
        {
            let database = Database::open(&path).unwrap();
            database.upsert_project(&project).unwrap();
            database
                .begin_operation("operation-interrupted", "up", &project.path, Some(&context))
                .unwrap();
            assert_eq!(
                database.operation_history(&project.path).unwrap()[0].state,
                "running"
            );
        }

        let reopened = Database::open(&path).unwrap();
        let history = reopened.operation_history(&project.path).unwrap();
        let recovered = &history[0];
        assert_eq!(recovered.state, "failed");
        assert_eq!(
            recovered.outcome.as_ref().unwrap().resource_state,
            "possiblyModified"
        );
        assert!(recovered.outcome.as_ref().unwrap().retryable);
        assert_eq!(recovered.environment_binding.as_deref(), None);
        assert_eq!(
            reopened
                .operation_history_for_environment(&project.path, Some("dev"))
                .unwrap()[0]
                .environment_binding
                .as_deref(),
            Some("current")
        );
        assert!(reopened.evidence_operations(&project.path).unwrap()[0]
            .context
            .is_none());
        assert_eq!(reopened.projects().unwrap()[0].state, "attention");
    }

    #[test]
    fn old_and_new_timestamps_sort_within_one_second() {
        use crate::timestamp::Timestamp;

        let directory = tempdir().unwrap();
        let database = Database::open(&directory.path().join("state.sqlite")).unwrap();
        let build_project = |id: &str, timestamp: &str| ProjectSummary {
            id: id.into(),
            name: id.into(),
            path: directory.path().join(id).display().to_string(),
            environment: Some("dev".into()),
            template_id: None,
            revision: None,
            last_operation: Some(timestamp.into()),
            state: "ready".into(),
        };
        let old_before = "2026-11-22T12:34:56+00:00";
        let new_whole = Timestamp::parse("2026-11-22T12:34:56Z").unwrap().format();
        let old_middle = "2026-11-22T12:34:56.000000001+00:00";
        let new_fraction = Timestamp::parse("2026-11-22T12:34:56.001003Z")
            .unwrap()
            .format();
        let old_after = "2026-11-22T12:34:56.001003001+00:00";
        assert_eq!(new_whole, old_before);

        let active = build_project("new", &new_whole);
        let other = build_project("old", old_after);
        database.upsert_project(&active).unwrap();
        database.upsert_project(&other).unwrap();
        let connection = database.lock().unwrap();
        for (id, started, completed) in [
            ("new-whole", new_whole.as_str(), Some(new_whole.as_str())),
            ("old-middle", old_before, Some(old_middle)),
            (
                "new-fraction",
                new_whole.as_str(),
                Some(new_fraction.as_str()),
            ),
            ("old-after", old_after, None),
        ] {
            connection
                .execute(
                    "INSERT INTO operation_history (id, project_path, kind, state, started_at, completed_at, summary)
                     VALUES (?1, ?2, 'refresh', 'succeeded', ?3, ?4, 'Synthetic history.')",
                    rusqlite::params![id, active.path, started, completed],
                )
                .unwrap();
        }
        drop(connection);

        assert_eq!(
            database
                .projects()
                .unwrap()
                .into_iter()
                .map(|p| p.id)
                .collect::<Vec<_>>(),
            ["old", "new"]
        );
        let expected = ["old-after", "new-fraction", "old-middle", "new-whole"];
        assert_eq!(
            database
                .operation_history(&active.path)
                .unwrap()
                .into_iter()
                .map(|event| event.operation_id)
                .collect::<Vec<_>>(),
            expected
        );
        assert_eq!(
            database
                .evidence_operations(&active.path)
                .unwrap()
                .into_iter()
                .map(|event| event.id)
                .collect::<Vec<_>>(),
            expected
        );
    }

    #[test]
    fn operation_history_redacts_messages_at_the_storage_boundary() {
        let directory = tempdir().unwrap();
        let database = Database::open(&directory.path().join("state.sqlite")).unwrap();
        let event = OperationEvent {
            operation_id: "operation-secret".into(),
            kind: "preview".into(),
            state: "failed".into(),
            timestamp: "2026-08-05T12:00:00Z".into(),
            stream: "system".into(),
            level: "error".into(),
            message: "token=super-secret-value".into(),
            progress: None,
            outcome: Some(OperationOutcome {
                resource_state: "unchanged".into(),
                summary: "password=super-secret-value".into(),
                guidance: "Retry without Authorization: Bearer abcdefghijklmnopqrstuvwxyz".into(),
                retryable: true,
            }),
            environment_binding: None,
            exit_code: None,
        };

        database
            .record_operation(&event, directory.path().to_str().unwrap())
            .unwrap();
        let history = database
            .operation_history(directory.path().to_str().unwrap())
            .unwrap();
        let serialized = serde_json::to_string(&history).unwrap();
        assert!(!serialized.contains("super-secret-value"));
        assert!(!serialized.contains("abcdefghijklmnopqrstuvwxyz"));
        assert!(serialized.contains("[REDACTED]"));
    }

    #[test]
    fn evidence_context_is_private_and_legacy_rows_remain_contextless() {
        let directory = tempdir().unwrap();
        let database = Database::open(&directory.path().join("state.sqlite")).unwrap();
        let project = ProjectSummary {
            id: "project-example".into(),
            name: "sample".into(),
            path: directory.path().display().to_string(),
            environment: Some("dev".into()),
            template_id: Some("example".into()),
            revision: Some("0".repeat(40)),
            last_operation: None,
            state: "ready".into(),
        };
        database.upsert_project(&project).unwrap();
        let event = OperationEvent {
            operation_id: "22222222-2222-2222-2222-222222222222".into(),
            kind: "up".into(),
            state: "succeeded".into(),
            timestamp: "2026-09-20T12:00:00Z".into(),
            stream: "system".into(),
            level: "success".into(),
            message: "complete".into(),
            progress: Some(100),
            outcome: None,
            environment_binding: None,
            exit_code: None,
        };
        let context = OperationEvidenceContext {
            project_id: project.id.clone(),
            environment: "dev".into(),
            azure_cloud: Some("AzureCloud".into()),
            tenant_id: Some("00000000-0000-0000-0000-000000000000".into()),
            subscription_id: Some("11111111-1111-1111-1111-111111111111".into()),
            resource_group: Some("rg-example-dev".into()),
            template_id: "example".into(),
            revision: Some("0".repeat(40)),
            contract_digest: Some("a".repeat(64)),
        };
        database
            .record_operation_with_context(&event, &project.path, Some(&context))
            .unwrap();
        assert_eq!(
            database
                .operation_history_for_environment(&project.path, Some("dev"))
                .unwrap()[0]
                .environment_binding
                .as_deref(),
            Some("current")
        );
        assert_eq!(
            database
                .operation_history_for_environment(&project.path, Some("staging"))
                .unwrap()[0]
                .environment_binding
                .as_deref(),
            Some("other")
        );
        assert!(
            !serde_json::to_string(&database.operation_history(&project.path).unwrap())
                .unwrap()
                .contains("rg-example-dev")
        );
        let evidence = database.evidence_operations(&project.path).unwrap();
        assert_eq!(
            evidence[0]
                .context
                .as_ref()
                .unwrap()
                .resource_group
                .as_deref(),
            Some("rg-example-dev")
        );

        let mut legacy = event;
        legacy.operation_id = "33333333-3333-3333-3333-333333333333".into();
        database.record_operation(&legacy, &project.path).unwrap();
        let history = database
            .operation_history_for_environment(&project.path, Some("dev"))
            .unwrap();
        assert_eq!(
            history
                .iter()
                .find(|item| item.operation_id == legacy.operation_id)
                .unwrap()
                .environment_binding
                .as_deref(),
            Some("unbound")
        );
        assert!(database
            .evidence_operations(&project.path)
            .unwrap()
            .iter()
            .any(|item| item.id == legacy.operation_id && item.context.is_none()));
    }

    #[test]
    fn malformed_json_is_quarantined_instead_of_blocking_startup() {
        let directory = tempdir().unwrap();
        let database = Database::open(&directory.path().join("state.sqlite")).unwrap();
        {
            let connection = database.lock().unwrap();
            connection
                .execute(
                    "INSERT INTO catalog_sources
                     (id, label, url, trusted, accepted_catalog_json)
                     VALUES ('broken', 'Broken', 'https://example.com/catalog.json', 1, '{')",
                    [],
                )
                .unwrap();
            connection
                .execute(
                    "INSERT INTO app_settings (id, values_json, updated_at)
                     VALUES (1, '{', '2026-08-05T12:00:00Z')",
                    [],
                )
                .unwrap();
            connection
                .execute(
                    "INSERT INTO wizard_drafts (project_key, values_json, updated_at)
                     VALUES ('broken', '{', '2026-08-05T12:00:00Z')",
                    [],
                )
                .unwrap();
        }

        assert!(database.accepted_catalogs().unwrap().is_empty());
        assert_eq!(database.app_settings().unwrap(), AppSettings::default());
        assert!(database.load_draft("broken").unwrap().is_none());
        let connection = database.lock().unwrap();
        let trusted: bool = connection
            .query_row(
                "SELECT trusted FROM catalog_sources WHERE id = 'broken'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert!(!trusted);
    }

    #[test]
    fn legacy_catalog_urls_with_credentials_are_deleted() {
        let directory = tempdir().unwrap();
        let database = Database::open(&directory.path().join("state.sqlite")).unwrap();
        database
            .lock()
            .unwrap()
            .execute(
                "INSERT INTO catalog_sources
                 (id, label, url, trusted, accepted_catalog_json)
                 VALUES ('private-url', 'Private URL', 'https://example.com/catalog.json?sig=secret', 1, '{}')",
                [],
            )
            .unwrap();

        assert!(database.accepted_catalogs().unwrap().is_empty());
        let count: i64 = database
            .lock()
            .unwrap()
            .query_row(
                "SELECT COUNT(*) FROM catalog_sources WHERE id = 'private-url'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(count, 0);
    }

    #[test]
    fn clearing_local_data_preserves_user_project_folders() {
        let directory = tempdir().unwrap();
        let project_path = directory.path().join("project");
        std::fs::create_dir(&project_path).unwrap();
        std::fs::write(project_path.join("azure.yaml"), "name: sample").unwrap();
        let database = Database::open(&directory.path().join("state.sqlite")).unwrap();
        database
            .upsert_project(&ProjectSummary {
                id: "sample".into(),
                name: "Sample".into(),
                path: project_path.display().to_string(),
                environment: Some("dev".into()),
                template_id: Some("sample".into()),
                revision: None,
                last_operation: None,
                state: "ready".into(),
            })
            .unwrap();
        database
            .save_draft("sample", &serde_json::json!({"location": "westus2"}))
            .unwrap();
        database
            .save_app_settings(&AppSettings {
                theme: ThemePreference::Dark,
                navigation_expanded: false,
            })
            .unwrap();

        database.clear_local_data().unwrap();

        assert!(database.projects().unwrap().is_empty());
        assert!(database.load_draft("sample").unwrap().is_none());
        assert_eq!(database.app_settings().unwrap(), AppSettings::default());
        assert!(project_path.join("azure.yaml").is_file());
    }
}
