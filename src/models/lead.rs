use std::collections::HashMap;
use std::sync::{Arc, RwLock};

use laravel::db::{self, AnyRow, Condition, FromRow, Values, col};
use laravel::stream::TryStreamExt;
use laravel::time::{Dates, Timestamp, ToSpan};
use serde::{Deserialize, Serialize};

use crate::config::GoogleAdsConversionsConfig;
use crate::contracts::{BoxStoreFuture, HasConversions, LeadStats, LeadStore};
use crate::dto::{ConversionRecord, TrackingData};

/// Default Eloquent-style model representing a visitor lead and its conversions.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Lead {
    pub id: Option<i64>,
    pub gclid: Option<String>,
    pub gbraid: Option<String>,
    pub wbraid: Option<String>,
    pub visitor_id: Option<String>,
    pub conversions: Option<Vec<ConversionRecord>>,
    pub landing_page: Option<String>,
    pub source: Option<String>,
    pub utm_source: Option<String>,
    pub utm_medium: Option<String>,
    pub utm_campaign: Option<String>,
    pub utm_content: Option<String>,
    pub utm_term: Option<String>,
    pub gad_source: Option<String>,
    pub gad_campaignid: Option<String>,
    pub created_at: Option<Timestamp>,
    pub updated_at: Option<Timestamp>,
    #[serde(skip)]
    modified: bool,
}

impl Lead {
    /// Create a new unsaved [`Lead`].
    #[must_use]
    pub fn new() -> Self {
        Self {
            modified: true,
            ..Self::default()
        }
    }

    /// Mark this lead as clean (persisted).
    pub fn mark_clean(&mut self) {
        self.modified = false;
    }

    /// Return the conversions slice (empty when `None`).
    #[must_use]
    pub fn conversions_slice(&self) -> &[ConversionRecord] {
        self.conversions.as_deref().unwrap_or(&[])
    }
}

impl HasConversions for Lead {
    fn get_gclid(&self) -> Option<&str> {
        self.gclid.as_deref()
    }

    fn set_gclid(&mut self, gclid: Option<String>) {
        if self.gclid != gclid {
            self.gclid = gclid;
            self.modified = true;
        }
    }

    fn get_gbraid(&self) -> Option<&str> {
        self.gbraid.as_deref()
    }

    fn set_gbraid(&mut self, gbraid: Option<String>) {
        if self.gbraid != gbraid {
            self.gbraid = gbraid;
            self.modified = true;
        }
    }

    fn get_wbraid(&self) -> Option<&str> {
        self.wbraid.as_deref()
    }

    fn set_wbraid(&mut self, wbraid: Option<String>) {
        if self.wbraid != wbraid {
            self.wbraid = wbraid;
            self.modified = true;
        }
    }

    fn get_visitor_id(&self) -> Option<&str> {
        self.visitor_id.as_deref()
    }

    fn set_visitor_id(&mut self, visitor_id: Option<String>) {
        if self.visitor_id != visitor_id {
            self.visitor_id = visitor_id;
            self.modified = true;
        }
    }

    fn get_conversions(&self) -> &[ConversionRecord] {
        self.conversions_slice()
    }

    fn set_conversions(&mut self, conversions: Vec<ConversionRecord>) {
        self.conversions = Some(conversions);
        self.modified = true;
    }

    fn fill_tracking_data(&mut self, data: &TrackingData) {
        if !data.visitor_id.is_empty() {
            let vid = Some(data.visitor_id.clone());
            if self.visitor_id != vid {
                self.visitor_id = vid;
                self.modified = true;
            }
        }
        assign_opt(
            &mut self.landing_page,
            &data.landing_page,
            &mut self.modified,
        );
        assign_opt(&mut self.source, &data.source, &mut self.modified);
        assign_opt(&mut self.gclid, &data.gclid, &mut self.modified);
        assign_opt(&mut self.gbraid, &data.gbraid, &mut self.modified);
        assign_opt(&mut self.wbraid, &data.wbraid, &mut self.modified);

        for (key, value) in &data.tracked_parameters {
            match key.as_str() {
                "utm_source" => assign_opt(&mut self.utm_source, value, &mut self.modified),
                "utm_medium" => assign_opt(&mut self.utm_medium, value, &mut self.modified),
                "utm_campaign" => assign_opt(&mut self.utm_campaign, value, &mut self.modified),
                "utm_content" => assign_opt(&mut self.utm_content, value, &mut self.modified),
                "utm_term" => assign_opt(&mut self.utm_term, value, &mut self.modified),
                "gad_source" => assign_opt(&mut self.gad_source, value, &mut self.modified),
                "gad_campaignid" => assign_opt(&mut self.gad_campaignid, value, &mut self.modified),
                _ => {}
            }
        }
    }

    fn is_modified(&self) -> bool {
        self.modified || self.id.is_none()
    }
}

fn assign_opt(target: &mut Option<String>, incoming: &Option<String>, modified: &mut bool) {
    if let Some(val) = incoming
        && target.as_ref() != Some(val)
    {
        *target = Some(val.clone());
        *modified = true;
    } else if incoming.is_none() && target.is_some() {
        // Match Eloquent fill(): explicitly tracked null parameters update the column.
        *target = None;
        *modified = true;
    }
}

impl FromRow for Lead {
    fn from_row(row: &AnyRow) -> laravel::Result<Self> {
        let id: i64 = row.try_get("id")?;
        let conversions_val: Option<serde_json::Value> =
            match row.try_get::<Option<serde_json::Value>>("conversions") {
                Ok(v) => v,
                Err(_) => row
                    .try_get::<Option<String>>("conversions")
                    .ok()
                    .flatten()
                    .and_then(|s| serde_json::from_str(&s).ok()),
            };

        let conversions = match conversions_val {
            Some(serde_json::Value::Null) | None => None,
            Some(val) => Some(serde_json::from_value(val)?),
        };

        Ok(Self {
            id: Some(id),
            gclid: row.try_get::<Option<String>>("gclid").ok().flatten(),
            gbraid: row.try_get::<Option<String>>("gbraid").ok().flatten(),
            wbraid: row.try_get::<Option<String>>("wbraid").ok().flatten(),
            visitor_id: row.try_get::<Option<String>>("visitor_id").ok().flatten(),
            conversions,
            landing_page: row.try_get::<Option<String>>("landing_page").ok().flatten(),
            source: row.try_get::<Option<String>>("source").ok().flatten(),
            utm_source: row.try_get::<Option<String>>("utm_source").ok().flatten(),
            utm_medium: row.try_get::<Option<String>>("utm_medium").ok().flatten(),
            utm_campaign: row.try_get::<Option<String>>("utm_campaign").ok().flatten(),
            utm_content: row.try_get::<Option<String>>("utm_content").ok().flatten(),
            utm_term: row.try_get::<Option<String>>("utm_term").ok().flatten(),
            gad_source: row.try_get::<Option<String>>("gad_source").ok().flatten(),
            gad_campaignid: row
                .try_get::<Option<String>>("gad_campaignid")
                .ok()
                .flatten(),
            created_at: row
                .try_get::<Option<Timestamp>>("created_at")
                .ok()
                .flatten(),
            updated_at: row
                .try_get::<Option<Timestamp>>("updated_at")
                .ok()
                .flatten(),
            modified: false,
        })
    }
}

/// Default [`LeadStore`] implementation backed by `laravel::db::table`.
#[derive(Debug, Clone)]
pub struct DatabaseLeadStore {
    table: String,
    schema_cache: Arc<RwLock<Option<HashMap<String, bool>>>>,
}

impl Default for DatabaseLeadStore {
    fn default() -> Self {
        Self::new("leads")
    }
}

impl DatabaseLeadStore {
    /// Create a store targeting a specific database table name.
    #[must_use]
    pub fn new(table: impl Into<String>) -> Self {
        Self {
            table: table.into(),
            schema_cache: Arc::new(RwLock::new(None)),
        }
    }

    /// Create a store from package configuration.
    #[must_use]
    pub fn from_config(config: &GoogleAdsConversionsConfig) -> Self {
        Self::new(config.table.clone())
    }

    async fn load_columns(&self) -> laravel::Result<HashMap<String, bool>> {
        if let Ok(guard) = self.schema_cache.read()
            && let Some(cached) = guard.as_ref()
        {
            return Ok(cached.clone());
        }

        let mut map = HashMap::new();
        if let Ok(conn) = db::default_connection()
            && let Ok(cols) = conn.schema().columns(&self.table).await
        {
            for column in cols {
                map.insert(column.name.to_ascii_lowercase(), column.nullable);
            }
        }

        if let Ok(mut guard) = self.schema_cache.write() {
            *guard = Some(map.clone());
        }

        Ok(map)
    }

    fn build_values(
        &self,
        lead: &Lead,
        columns: &HashMap<String, bool>,
    ) -> laravel::Result<Values> {
        let mut values = Values::new();
        let has = |name: &str| columns.is_empty() || columns.contains_key(name);

        if has("gclid") {
            values = values.set("gclid", lead.gclid.clone());
        }
        if has("gbraid") {
            values = values.set("gbraid", lead.gbraid.clone());
        }
        if has("wbraid") {
            values = values.set("wbraid", lead.wbraid.clone());
        }
        if has("visitor_id") {
            values = values.set("visitor_id", lead.visitor_id.clone());
        }
        if has("conversions") {
            let json_val: Option<serde_json::Value> = match &lead.conversions {
                Some(list) => Some(serde_json::to_value(list)?),
                None => None,
            };
            values = values.set("conversions", json_val);
        }
        if has("landing_page") {
            values = values.set("landing_page", lead.landing_page.clone());
        }
        if has("source") {
            values = values.set("source", lead.source.clone());
        }
        if has("utm_source") {
            values = values.set("utm_source", lead.utm_source.clone());
        }
        if has("utm_medium") {
            values = values.set("utm_medium", lead.utm_medium.clone());
        }
        if has("utm_campaign") {
            values = values.set("utm_campaign", lead.utm_campaign.clone());
        }
        if has("utm_content") {
            values = values.set("utm_content", lead.utm_content.clone());
        }
        if has("utm_term") {
            values = values.set("utm_term", lead.utm_term.clone());
        }
        if has("gad_source") {
            values = values.set("gad_source", lead.gad_source.clone());
        }
        if has("gad_campaignid") {
            values = values.set("gad_campaignid", lead.gad_campaignid.clone());
        }
        if has("created_at")
            && let Some(created_at) = lead.created_at
        {
            values = values.set("created_at", created_at);
        }
        if has("updated_at")
            && let Some(updated_at) = lead.updated_at
        {
            values = values.set("updated_at", updated_at);
        }

        Ok(values)
    }
}

impl LeadStore for DatabaseLeadStore {
    fn has_column<'a>(&'a self, column: &'a str) -> BoxStoreFuture<'a, bool> {
        Box::pin(async move {
            let cols = self.load_columns().await?;
            Ok(cols.contains_key(&column.to_ascii_lowercase()))
        })
    }

    fn column_is_nullable<'a>(&'a self, column: &'a str) -> BoxStoreFuture<'a, bool> {
        Box::pin(async move {
            let cols = self.load_columns().await?;
            Ok(cols
                .get(&column.to_ascii_lowercase())
                .copied()
                .unwrap_or(true))
        })
    }

    fn flush_column_cache(&self) {
        if let Ok(mut guard) = self.schema_cache.write() {
            *guard = None;
        }
    }

    fn find_by_click_id<'a>(&'a self, click_id: &'a str) -> BoxStoreFuture<'a, Option<Lead>> {
        Box::pin(async move {
            let cols = self.load_columns().await?;
            let has_gclid = cols.is_empty() || cols.contains_key("gclid");
            let has_gbraid = cols.is_empty() || cols.contains_key("gbraid");
            let has_wbraid = cols.is_empty() || cols.contains_key("wbraid");

            let mut cond: Option<Condition> = None;
            if has_gclid {
                cond = Some(col("gclid").eq(click_id));
            }
            if has_gbraid {
                let c = col("gbraid").eq(click_id);
                cond = Some(match cond {
                    Some(prev) => prev | c,
                    None => c,
                });
            }
            if has_wbraid {
                let c = col("wbraid").eq(click_id);
                cond = Some(match cond {
                    Some(prev) => prev | c,
                    None => c,
                });
            }

            let Some(condition) = cond else {
                return Ok(None);
            };

            db::table(self.table.as_str())
                .filter(condition)
                .limit(1)
                .first::<Lead>()
                .await
        })
    }

    fn find_latest_by_visitor_id<'a>(
        &'a self,
        visitor_id: &'a str,
        require_click_id: bool,
    ) -> BoxStoreFuture<'a, Option<Lead>> {
        Box::pin(async move {
            let cols = self.load_columns().await?;
            let has_gclid = cols.is_empty() || cols.contains_key("gclid");
            let has_gbraid = cols.is_empty() || cols.contains_key("gbraid");
            let has_wbraid = cols.is_empty() || cols.contains_key("wbraid");

            let mut query = db::table(self.table.as_str()).filter(col("visitor_id").eq(visitor_id));

            if require_click_id {
                let mut click_cond: Option<Condition> = None;
                if has_gclid {
                    click_cond = Some(col("gclid").is_not_null());
                }
                if has_gbraid {
                    let c = col("gbraid").is_not_null();
                    click_cond = Some(match click_cond {
                        Some(prev) => prev | c,
                        None => c,
                    });
                }
                if has_wbraid {
                    let c = col("wbraid").is_not_null();
                    click_cond = Some(match click_cond {
                        Some(prev) => prev | c,
                        None => c,
                    });
                }
                let Some(cond) = click_cond else {
                    return Ok(None);
                };
                query = query.filter(cond);
            }

            query
                .order_by(col("created_at").desc())
                .order_by(col("id").desc())
                .limit(1)
                .first::<Lead>()
                .await
        })
    }

    fn find_all_by_visitor_id<'a>(&'a self, visitor_id: &'a str) -> BoxStoreFuture<'a, Vec<Lead>> {
        Box::pin(async move {
            db::table(self.table.as_str())
                .filter(col("visitor_id").eq(visitor_id))
                .get::<Lead>()
                .await
        })
    }

    fn find_with_conversions(&self) -> BoxStoreFuture<'_, Vec<Lead>> {
        Box::pin(async move {
            let mut results = Vec::new();
            let mut pages = db::table(self.table.as_str())
                .filter(col("conversions").is_not_null())
                .chunk_by_id::<Lead>(100, "id");

            while let Some(chunk) = pages.try_next().await? {
                results.extend(chunk);
            }

            Ok(results)
        })
    }

    fn find_by_ids_with_conversions<'a>(&'a self, ids: &'a [i64]) -> BoxStoreFuture<'a, Vec<Lead>> {
        Box::pin(async move {
            if ids.is_empty() {
                return Ok(Vec::new());
            }

            db::table(self.table.as_str())
                .filter(col("conversions").is_not_null())
                .filter(col("id").is_in(ids))
                .order_by(col("id").asc())
                .get::<Lead>()
                .await
        })
    }

    fn save<'a>(&'a self, lead: &'a mut Lead) -> BoxStoreFuture<'a, ()> {
        Box::pin(async move {
            let cols = self.load_columns().await?;
            let now_ts = Timestamp::from(laravel::now());

            if lead.created_at.is_none() {
                lead.created_at = Some(now_ts);
            }
            lead.updated_at = Some(now_ts);

            let values = self.build_values(lead, &cols)?;

            if let Some(id) = lead.id {
                db::table(self.table.as_str())
                    .filter(col("id").eq(id))
                    .update(values)
                    .await?;
            } else {
                let id = db::table(self.table.as_str())
                    .insert_get_id(values, "id")
                    .await?;
                lead.id = Some(id);
            }

            lead.mark_clean();
            Ok(())
        })
    }

    fn delete_by_visitor_id<'a>(&'a self, visitor_id: &'a str) -> BoxStoreFuture<'a, u64> {
        Box::pin(async move {
            db::table(self.table.as_str())
                .filter(col("visitor_id").eq(visitor_id))
                .delete()
                .await
        })
    }

    fn prune_expired(&self, retention_days: u64, prune_pending: bool) -> BoxStoreFuture<'_, u64> {
        Box::pin(async move {
            let days = i64::try_from(retention_days).unwrap_or(90);
            let cutoff = Timestamp::from(laravel::now().minus(days.days()));

            let candidates: Vec<Lead> = db::table(self.table.as_str())
                .filter(col("created_at").le(cutoff))
                .get::<Lead>()
                .await?;

            let ids_to_delete: Vec<i64> = candidates
                .into_iter()
                .filter(|lead| {
                    if prune_pending {
                        return true;
                    }
                    !lead.conversions_slice().iter().any(|c| {
                        matches!(
                            c.status,
                            crate::dto::ConversionStatus::Pending
                                | crate::dto::ConversionStatus::Failed
                        )
                    })
                })
                .filter_map(|lead| lead.id)
                .collect();

            if ids_to_delete.is_empty() {
                return Ok(0);
            }

            let mut deleted = 0_u64;
            for chunk in ids_to_delete.chunks(500) {
                deleted += db::table(self.table.as_str())
                    .filter(col("id").is_in(chunk))
                    .delete()
                    .await?;
            }

            Ok(deleted)
        })
    }

    fn diagnostic_stats_since(&self, since_epoch: i64) -> BoxStoreFuture<'_, LeadStats> {
        Box::pin(async move {
            let since_ts = Timestamp::from_second(since_epoch).unwrap_or_else(|_| Timestamp::now());
            let cols = self.load_columns().await?;
            let has_gclid = cols.contains_key("gclid");
            let has_gbraid = cols.contains_key("gbraid");
            let has_wbraid = cols.contains_key("wbraid");

            let base = db::table(self.table.as_str()).filter(col("created_at").ge(since_ts));
            let total_leads = base.count().await?;

            let unattributable_leads = if has_gclid || has_gbraid || has_wbraid {
                let mut q = db::table(self.table.as_str()).filter(col("created_at").ge(since_ts));
                if has_gclid {
                    q = q.filter(col("gclid").is_null());
                }
                if has_gbraid {
                    q = q.filter(col("gbraid").is_null());
                }
                if has_wbraid {
                    q = q.filter(col("wbraid").is_null());
                }
                q.count().await?
            } else {
                total_leads
            };

            let misfiled_braids = if has_gclid {
                db::table(self.table.as_str())
                    .filter(col("created_at").ge(since_ts))
                    .filter(col("gclid").is_not_null())
                    .filter(col("gclid").like("0AAAAA%"))
                    .count()
                    .await?
            } else {
                0
            };

            Ok(LeadStats {
                total_leads,
                unattributable_leads,
                misfiled_braids,
            })
        })
    }

    fn columns_snapshot(&self) -> BoxStoreFuture<'_, HashMap<String, bool>> {
        Box::pin(async move { self.load_columns().await })
    }
}
