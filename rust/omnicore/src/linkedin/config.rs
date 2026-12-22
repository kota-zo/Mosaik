//! The values of linkedin.com's web client that change with its releases: GraphQL query IDs,
//! the front-end version, the realtime topic maps. All in one place, with the defaults known
//! today; the setting "linkedin.config" (a JSON object with any of these keys) overrides them
//! without a new version of the app.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

/// The setting that overrides the defaults below (any subset of the keys).
pub const OVERRIDE_KEY: &str = "linkedin.config";

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Config {
    /// The web front-end's build ("mpVersion" / "clientVersion" of X-LI-Track).
    pub mp_version: String,
    /// The inbox, page by page, newest first.
    pub q_conversations: String,
    /// The changes since a sync token: the first call (no token yet), then the next ones.
    pub q_sync_first: String,
    pub q_sync: String,
    /// The one-to-one chat with a member.
    pub q_by_recipients: String,
    /// A chat's messages around a time, then older pages by cursor.
    pub q_messages_anchor: String,
    pub q_messages_cursor: String,
    /// Who reacted to a message with one emoji.
    pub q_reactors: String,
    /// The people search of a new message (connections, people, coworkers).
    pub q_typeahead: String,
    /// A feed post shared in a message (its preview).
    pub q_feed_update: String,
    /// The realtime decoration of each topic (X-LI-Query-Map).
    pub realtime_queries: BTreeMap<String, String>,
    /// X-LI-Recipe-Map.
    pub recipes: BTreeMap<String, String>,
}

const REALTIME: &[(&[&str], &str)] = &[
    (&["conversationsTopic", "conversationsBroadcastTopic"], "voyagerMessagingDashMessengerRealtimeDecoration.f855048b390b286e513d7b23c59efee3"),
    (&["conversationDeletesTopic", "conversationDeletesBroadcastTopic"], "voyagerMessagingDashMessengerRealtimeDecoration.282abe5fa1a242cb76825c32dbbfaede"),
    (&["messageReactionSummariesTopic", "messageReactionSummariesBroadcastTopic"], "voyagerMessagingDashMessengerRealtimeDecoration.85ff5a1aabf7c52f40aa85ccc84e3bf5"),
    (&["messageSeenReceiptsTopic", "messageSeenReceiptsBroadcastTopic"], "voyagerMessagingDashMessengerRealtimeDecoration.e23d3971dc83a115b03584cf2381256c"),
    (&["messagesTopic", "messagesBroadcastTopic"], "voyagerMessagingDashMessengerRealtimeDecoration.db0f1d3f53747f49f3fd87b139df9eda"),
    (&["replySuggestionTopicV2", "replySuggestionBroadcastTopic"], "voyagerMessagingDashMessengerRealtimeDecoration.412964c3f7f5a67fb0e56b6bb3a00028"),
    (&["typingIndicatorsTopic", "typingIndicatorsBroadcastTopic"], "voyagerMessagingDashMessengerRealtimeDecoration.234ce03cd062b2438dae060ca854a6d2"),
    (&["messagingSecondaryPreviewBannerTopic"], "voyagerMessagingDashRealtimeDecoration.9097a3c8f773d84be8835e22906392f8"),
    (&["messageDraftsTopic"], "voyagerMessagingDashMessengerRealtimeDecoration.fcf7b54d258c27799a693785bd4fcc11"),
    (&["conversationDraftsTopic"], "voyagerMessagingDashMessengerRealtimeDecoration.a43ce157d7114b1a0f8da5e02a60ce38"),
    (&["messageDraftDeletesTopic"], "voyagerMessagingDashMessengerRealtimeDecoration.e3e4c7121838321a42752b55f487a73e"),
    (&["conversationDraftDeletesTopic"], "voyagerMessagingDashMessengerRealtimeDecoration.5288036a2c0e63f49d34ee32b139976c"),
    (&["reactionsTopic"], "liveVideoVoyagerSocialDashRealtimeDecoration.b8b33dedca7efbe34f1d7e84c3b3aa81"),
    (&["commentsTopic"], "liveVideoVoyagerSocialDashRealtimeDecoration.0d233352d6aaf35ff00b8e67e9cd4859"),
    (&["reactionsOnCommentsTopic"], "liveVideoVoyagerSocialDashRealtimeDecoration.0a181b05b3751f72ae3eb489b77e3245"),
    (&["socialPermissionsPersonalTopic"], "liveVideoVoyagerSocialDashRealtimeDecoration.170bf3bfbcca1da322e34f34f37fb954"),
    (&["liveVideoPostTopic"], "liveVideoVoyagerFeedDashLiveUpdatesRealtimeDecoration.726419c8f8e2d4758a37529c0443f0c4"),
    (&["generatedJobDescriptionsTopic"], "voyagerHiringDashRealtimeDecoration.58501bc70ea8ce6b858527fb1be95007"),
    (&["coachStreamingResponsesTopic"], "voyagerCoachDashGaiRealtimeDecoration.16fee9ca81ffced2df152c557f0f9c66"),
    (&["realtimeSearchResultClustersTopic"], "voyagerSearchDashRealtimeDecoration.7a2ea8ee07de9b18830e4548c43eaf1e"),
    (&["memberVerificationResultsPersonalTopic"], "voyagerTrustDashVerificationRealTimeDecoration.78d27e95dba97623a3f209212e7ecbf3"),
];

const RECIPES: &[(&str, &str)] = &[
    ("inAppAlertsTopic", "com.linkedin.voyager.dash.deco.identity.notifications.InAppAlert-52"),
    ("professionalEventsTopic", "com.linkedin.voyager.dash.deco.events.ProfessionalEventDetailPage-63"),
    ("tabBadgeUpdateTopic", "com.linkedin.voyager.dash.deco.notifications.RealtimeBadgingItemCountsEvent-1"),
    ("topCardLiveVideoTopic", "com.linkedin.voyager.dash.deco.video.TopCardLiveVideo-10"),
];

impl Default for Config {
    fn default() -> Self {
        Self {
            mp_version: "1.13.40953".into(),
            q_conversations: "messengerConversations.9501074288a12f3ae9e3c7ea243bccbf".into(),
            q_sync_first: "messengerConversations.0d5e6781bbee71c3e51c8843c6519f48".into(),
            q_sync: "messengerConversations.74c17e85611b60b7ba2700481151a316".into(),
            q_by_recipients: "messengerConversations.63990ee9d2202d495e1dbbbbbc7b330c".into(),
            q_messages_anchor: "messengerMessages.d8ea76885a52fd5dc5c317078ab7c977".into(),
            q_messages_cursor: "messengerMessages.34c9888be71c8010fecfb575cb38308f".into(),
            q_reactors: "messengerMessagingParticipants.6bedbcf9406fa19045dc627ffc51f286".into(),
            q_typeahead: "voyagerMessagingDashMessagingTypeahead.7f566173ac0c94b510b3dc2b2a6763d4".into(),
            q_feed_update: "voyagerFeedDashUpdates.c2a318e55b634e20689c80e3dd11952e".into(),
            realtime_queries: REALTIME.iter().flat_map(|(topics, q)| topics.iter().map(move |t| (t.to_string(), q.to_string()))).collect(),
            recipes: RECIPES.iter().map(|(t, r)| (t.to_string(), r.to_string())).collect(),
        }
    }
}

impl Config {
    /// The defaults with the override's keys laid over (an unreadable override is ignored).
    pub fn with_override(raw: Option<&str>) -> Self {
        let base = Self::default();
        let Some(over) = raw.and_then(|r| serde_json::from_str::<Value>(r).ok()).filter(Value::is_object) else { return base };
        let mut v = serde_json::to_value(&base).unwrap_or(Value::Null);
        if let (Some(dst), Some(src)) = (v.as_object_mut(), over.as_object()) {
            // One bad entry (wrong type, empty ID) is left out alone: the others still count.
            let usable = |v: &Value| v.as_str().is_some_and(|s| !s.trim().is_empty());
            for (k, val) in src {
                // Maps are merged key by key (one topic's ID can change alone).
                match (dst.get_mut(k), val) {
                    (Some(Value::Object(d)), Value::Object(s)) => d.extend(s.iter().filter(|(_, v)| usable(v)).map(|(k, v)| (k.clone(), v.clone()))),
                    (Some(slot @ Value::String(_)), _) if usable(val) => *slot = val.clone(),
                    (Some(_), _) => log::warn!("linkedin config: override of {k} ignored"),
                    (None, _) => {}
                }
            }
        }
        serde_json::from_value(v).unwrap_or(base)
    }

    /// X-LI-Track as the web client sends it (when none was captured at login).
    pub fn default_track(&self) -> String {
        json!({
            "clientVersion": self.mp_version, "mpVersion": self.mp_version, "osName": "web", "deviceFormFactor": "DESKTOP",
            "mpName": "voyager-web", "displayDensity": 2, "displayWidth": 2880, "displayHeight": 1800,
        })
        .to_string()
    }

    /// The X-LI-Track to send: the one captured from the login page when it is voyager-web's,
    /// else ours (another front-end's would not match the messaging calls).
    pub fn track(&self, captured: Option<&str>) -> String {
        let ok = captured
            .and_then(|c| serde_json::from_str::<Value>(c).ok())
            .filter(|v| v["mpName"] == "voyager-web" && v["mpVersion"].as_str().is_some_and(|s| !s.is_empty()));
        match ok {
            Some(v) => v.to_string(),
            None => self.default_track(),
        }
    }

    /// X-LI-Query-Map, compact (one line, no spaces).
    pub fn query_map(&self) -> String {
        let topics: serde_json::Map<String, Value> =
            self.realtime_queries.iter().map(|(t, q)| (t.clone(), json!({ "queryId": q, "variables": {}, "extensions": {} }))).collect();
        json!({ "topicToGraphQLQueryParams": topics }).to_string()
    }

    /// X-LI-Recipe-Map, compact.
    pub fn recipe_map(&self) -> String {
        serde_json::to_string(&self.recipes).unwrap_or_else(|_| "{}".into())
    }
}

/// The front-end version a X-LI-Track names (the heartbeat must say the same).
pub fn mp_version_of(track: &str) -> Option<String> {
    serde_json::from_str::<Value>(track).ok()?["mpVersion"].as_str().filter(|s| !s.is_empty()).map(str::to_string)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_override_changes_only_its_keys() {
        let c = Config::with_override(Some(r#"{"mp_version":"1.13.5","realtime_queries":{"messagesTopic":"x.1"},"bogus":1}"#));
        assert_eq!(c.mp_version, "1.13.5");
        assert_eq!(c.realtime_queries["messagesTopic"], "x.1");
        assert_eq!(c.realtime_queries["typingIndicatorsTopic"], Config::default().realtime_queries["typingIndicatorsTopic"]);
        assert_eq!(c.q_conversations, Config::default().q_conversations);
        assert_eq!(Config::with_override(Some("not json")), Config::default());
        // A wrong type or an empty ID doesn't take the good entries with it.
        let c = Config::with_override(Some(r#"{"mp_version":"1.13.5","q_sync":7,"q_conversations":"","recipes":[],"realtime_queries":{"messagesTopic":3}}"#));
        assert_eq!(c, Config { mp_version: "1.13.5".into(), ..Config::default() });
    }

    #[test]
    fn maps_are_compact_and_complete() {
        let c = Config::default();
        let q = c.query_map();
        assert!(!q.contains(' ') && !q.contains('\n'));
        let v: Value = serde_json::from_str(&q).unwrap();
        assert_eq!(v["topicToGraphQLQueryParams"]["messagesTopic"]["queryId"], "voyagerMessagingDashMessengerRealtimeDecoration.db0f1d3f53747f49f3fd87b139df9eda");
        assert_eq!(v["topicToGraphQLQueryParams"]["messagesBroadcastTopic"]["variables"], json!({}));
        assert_eq!(v["topicToGraphQLQueryParams"].as_object().unwrap().len(), 28);
        assert!(c.recipe_map().contains("\"tabBadgeUpdateTopic\":\"com.linkedin.voyager.dash.deco.notifications.RealtimeBadgingItemCountsEvent-1\""));
    }

    #[test]
    fn the_track_is_voyager_webs() {
        let c = Config::default();
        assert_eq!(mp_version_of(&c.track(None)).as_deref(), Some("1.13.40953"));
        let captured = r#"{"clientVersion":"1.13.9","mpVersion":"1.13.9","osName":"web","mpName":"voyager-web"}"#;
        assert_eq!(mp_version_of(&c.track(Some(captured))).as_deref(), Some("1.13.9"));
        // Another front-end (A/B test): ours instead.
        let other = r#"{"clientVersion":"0.1","mpVersion":"0.1","mpName":"flagship-web"}"#;
        assert_eq!(mp_version_of(&c.track(Some(other))).as_deref(), Some("1.13.40953"));
    }
}
