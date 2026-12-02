use laravel::db::AnyTransaction;

use crate::config::GoogleAdsConversionsConfig;

pub async fn migrate(tx: &mut AnyTransaction<'_>) -> laravel::Result<()> {
    let table_name = laravel::config()
        .get::<GoogleAdsConversionsConfig>()
        .map_or_else(|| "leads".to_owned(), |cfg| cfg.table.clone());

    tx.schema()
        .create(&table_name, |table| {
            table.id();
            table.string("gclid").nullable().unique();
            table.string("gbraid").nullable().index();
            table.string("wbraid").nullable().index();
            table.string("visitor_id").nullable().index();
            table.json("conversions").nullable();
            table.text("landing_page").nullable();
            table.string("source").nullable();
            table.string("utm_source").nullable();
            table.string("utm_medium").nullable();
            table.string("utm_campaign").nullable();
            table.string("utm_content").nullable();
            table.string("utm_term").nullable();
            table.string("gad_source").nullable();
            table.string("gad_campaignid").nullable();
            table.timestamps();
        })
        .await
}
