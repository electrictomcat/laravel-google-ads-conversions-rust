use laravel::container::Inject;
use laravel::prelude::*;
use laravel::validation::ValidRequest;
use serde_json::{Value, json};

use crate::tracker::{GoogleAdsConversions, RecordConversion};

/// Validated request body accepted by `POST /api/google-ads/track-conversion`.
#[derive(Debug)]
#[laravel::input]
#[validate(anyone)]
pub struct TrackConversionInput {
    #[validate(required)]
    pub event: String,
    pub value: Option<f64>,
    #[validate(min_length(3), max_length(3))]
    pub currency: Option<String>,
    #[validate(max_length(255))]
    pub gclid: Option<String>,
    #[validate(max_length(255))]
    pub gbraid: Option<String>,
    #[validate(max_length(255))]
    pub wbraid: Option<String>,
    #[validate(max_length(255))]
    pub order_id: Option<String>,
}

/// Built-in route handler for client-side conversion beacons (`POST /api/google-ads/track-conversion`).
pub async fn track_conversion(
    tracker: Inject<GoogleAdsConversions>,
    input: ValidRequest<TrackConversionInput>,
) -> laravel::Result<Json<Value>> {
    let (form, request) = input.into_parts();

    let params = RecordConversion::new(form.event)
        .maybe_value(form.value)
        .maybe_currency(form.currency)
        .maybe_gclid(form.gclid)
        .maybe_gbraid(form.gbraid)
        .maybe_wbraid(form.wbraid)
        .maybe_order_id(form.order_id)
        .with_request(&request, &tracker)
        .await;

    let recorded = tracker.record(params).await?;

    Ok(Json(json!({ "success": recorded })))
}
