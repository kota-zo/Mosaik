// Following people on Instagram, as instagram.com does it (captured 1 Dec 2026 on the lab
// accounts): its profile button's GraphQL mutations to follow and unfollow (unfollowing also
// withdraws a request to a private account), "Remove" in the user's own followers list, and
// the follow state of a page of people, which the website asks for after each page of a list.

use serde_json::{Value, json};

use crate::engine::{Engine, EngineError};

type R<T> = Result<T, EngineError>;

pub const DOC_FOLLOW: (&str, &str) = ("usePolarisFollowMutation", "26508036048874888");
pub const DOC_UNFOLLOW: (&str, &str) = ("usePolarisUnfollowMutation", "27789106940691111");
/// Where the website says the button was (its profile page).
const NAV_CHAIN: &str = "PolarisProfilePostsTabRoot:profilePage:1:via_cold_start";
/// People per follow state request (the website asks for one list page, 12, at a time).
const SHOW_MANY: usize = 50;

fn digits(s: &str) -> bool {
    !s.is_empty() && s.chars().all(|c| c.is_ascii_digit())
}

fn flag(v: &Value, k: &str) -> bool {
    v.get(k).and_then(Value::as_bool).unwrap_or(false)
}

/// `{following, requested, followed_by}` from Instagram's friendship_status.
pub(crate) fn status_out(f: &Value) -> Value {
    json!({ "following": flag(f, "following"), "requested": flag(f, "outgoing_request"), "followed_by": flag(f, "followed_by") })
}

/// The follow state of each person of a show_many answer, by ID.
pub(crate) fn statuses_out(v: &Value) -> serde_json::Map<String, Value> {
    v.get("friendship_statuses")
        .and_then(Value::as_object)
        .map(|m| m.iter().map(|(id, f)| (id.clone(), json!({ "following": flag(f, "following"), "requested": flag(f, "outgoing_request") }))).collect())
        .unwrap_or_default()
}

/// Follows or unfollows someone as the profile's button does; `{following, requested,
/// followed_by}` as Instagram has it after.
pub(crate) async fn set_follow(ig: &crate::ig::Ig, user_id: &str, follow: bool) -> R<Value> {
    let f = if let Some(n) = ig.native_api() {
        // As the app: `friendships/create|destroy/{pk}/` (ig/native/profile.rs).
        n.set_follow(user_id, follow).await?
    } else {
        let (doc, root) = if follow { (DOC_FOLLOW, "xdt_create_friendship") } else { (DOC_UNFOLLOW, "xdt_destroy_friendship") };
        let vars = json!({ "target_user_id": user_id, "container_module": "profile", "nav_chain": NAV_CHAIN });
        let v = ig.graphql(doc, vars).await?;
        v.pointer(&format!("/{root}/friendship_status")).cloned().ok_or_else(|| EngineError::msg("Instagram did not answer"))?
    };
    let out = status_out(&f);
    let done = if follow { out["following"] == true || out["requested"] == true } else { out["following"] != true && out["requested"] != true };
    if !done {
        return Err(EngineError::msg(if follow { "Instagram did not follow this account" } else { "Instagram did not unfollow this account" }));
    }
    Ok(out)
}

#[uniffi::export]
impl Engine {
    /// Follows someone (their Instagram ID) or unfollows them; unfollowing also withdraws a
    /// follow request. Returns `{following, requested, followed_by}` as Instagram has it now:
    /// following a private account gives `requested`.
    pub fn instagram_follow(&self, login_id: String, user_id: String, follow: bool) -> R<String> {
        if !digits(&user_id) {
            return Err(EngineError::msg("bad user ID"));
        }
        let ig = self.ig.of_room(&login_id);
        let out = self.rt.block_on(async move { set_follow(&ig, &user_id, follow).await })?;
        Ok(out.to_string())
    }

    /// Removes someone from the user's followers (Instagram does not tell them).
    pub fn instagram_remove_follower(&self, login_id: String, user_id: String) -> R<()> {
        if !digits(&user_id) {
            return Err(EngineError::msg("bad user ID"));
        }
        let ig = self.ig.of_room(&login_id);
        let v = self.rt.block_on(async move { ig.api_post(&format!("friendships/remove_follower/{user_id}/"), &[]).await })?;
        if v.get("status").and_then(Value::as_str) != Some("ok") || v.pointer("/friendship_status/followed_by").and_then(Value::as_bool) == Some(true) {
            return Err(EngineError::msg("Instagram did not remove this follower"));
        }
        Ok(())
    }

    /// Whether the user follows each of these people (a JSON list of Instagram IDs), as a list
    /// page shows it: `{"<id>": {following, requested}}`.
    pub fn instagram_friendships(&self, login_id: String, ids_json: String) -> R<String> {
        let mut ids: Vec<String> = serde_json::from_str::<Vec<String>>(&ids_json).map_err(|_| EngineError::msg("bad list of people"))?;
        ids.retain(|i| digits(i));
        ids.dedup();
        let ig = self.ig.of(&login_id);
        let out = self.rt.block_on(async move {
            let mut out = serde_json::Map::new();
            for chunk in ids.chunks(SHOW_MANY) {
                let v = ig.api_post("friendships/show_many/", &[("user_ids", chunk.join(","))]).await?;
                out.extend(statuses_out(&v));
            }
            Ok::<_, EngineError>(out)
        })?;
        Ok(Value::Object(out).to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn follow_answers_are_read() {
        // As usePolarisFollowMutation answers for a private account, and show_many.
        let f = json!({"following": false, "outgoing_request": true, "followed_by": true, "is_bestie": false});
        assert_eq!(status_out(&f), json!({"following": false, "requested": true, "followed_by": true}));
        let v = json!({"friendship_statuses": {"1": {"following": true, "outgoing_request": false}, "2": {"outgoing_request": true}}, "status": "ok"});
        let m = statuses_out(&v);
        assert_eq!(m["1"], json!({"following": true, "requested": false}));
        assert_eq!(m["2"], json!({"following": false, "requested": true}));
        assert!(!digits("12a") && digits("55"));
    }
}
