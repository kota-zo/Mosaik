//! What LinkedIn's messaging GraphQL and realtime answers hold (com.linkedin.messenger.*),
//! read leniently: any field may be missing or null, unknown fields are ignored, and one
//! element that can't be read is skipped rather than failing its whole page.

use serde::{Deserialize, Deserializer};
use serde_json::Value;

/// A field that may be null: its default then.
fn nd<'de, D: Deserializer<'de>, T: Deserialize<'de> + Default>(d: D) -> Result<T, D::Error> {
    Ok(Option::<T>::deserialize(d)?.unwrap_or_default())
}

/// AttributedText: text with spans (mentions, links, formatting), offsets in code points.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Text {
    #[serde(deserialize_with = "nd")]
    pub text: String,
    #[serde(deserialize_with = "nd")]
    pub attributes: Vec<Attribute>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Attribute {
    #[serde(deserialize_with = "nd")]
    pub start: i64,
    #[serde(deserialize_with = "nd")]
    pub length: i64,
    #[serde(deserialize_with = "nd")]
    pub attribute_kind: Value,
}

impl Text {
    #[cfg(test)]
    /// The mentioned members' profile URNs with their spans (start, length), in code points;
    /// spans out of the text are dropped.
    pub fn mentions(&self) -> Vec<(usize, usize, String)> {
        let n = self.text.chars().count() as i64;
        self.attributes
            .iter()
            .filter(|a| a.start >= 0 && a.length > 0 && a.start < n)
            .filter_map(|a| {
                let urn = a.attribute_kind.pointer("/entity/urn")?.as_str()?.to_string();
                Some((a.start as usize, (a.length.min(n - a.start)) as usize, urn))
            })
            .collect()
    }
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct VectorImage {
    #[serde(deserialize_with = "nd")]
    pub root_url: String,
    #[serde(deserialize_with = "nd")]
    pub artifacts: Vec<Artifact>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Artifact {
    #[serde(deserialize_with = "nd")]
    pub width: i64,
    #[serde(deserialize_with = "nd")]
    pub height: i64,
    #[serde(deserialize_with = "nd")]
    pub file_identifying_url_path_segment: String,
    #[serde(deserialize_with = "nd")]
    pub expires_at: i64,
}

impl VectorImage {
    /// The largest artifact: (URL, width, height). A photo sent in a chat can come with no
    /// artifacts and its whole private link as the root URL (size unknown until downloaded).
    pub fn best(&self) -> Option<(String, i64, i64)> {
        let Some(a) = self.artifacts.iter().filter(|a| !a.file_identifying_url_path_segment.is_empty()).max_by_key(|a| (a.height, a.width)) else {
            let whole = self.root_url.starts_with("https://") && !self.root_url.ends_with('/');
            return whole.then(|| (self.root_url.clone(), 0, 0));
        };
        let url = if a.file_identifying_url_path_segment.starts_with("https://") {
            a.file_identifying_url_path_segment.clone()
        } else {
            format!("{}{}", self.root_url, a.file_identifying_url_path_segment)
        };
        Some((url, a.width, a.height))
    }

    pub fn best_url(&self) -> Option<String> {
        self.best().map(|b| b.0)
    }
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Participant {
    #[serde(deserialize_with = "nd")]
    pub entity_urn: String,
    #[serde(deserialize_with = "nd")]
    pub participant_type: ParticipantType,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ParticipantType {
    pub member: Option<Member>,
    pub organization: Option<Named>,
    pub custom: Option<Named>,
    pub agent: Option<Named>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Member {
    pub first_name: Option<Text>,
    pub last_name: Option<Text>,
    pub headline: Option<Text>,
    #[serde(deserialize_with = "nd")]
    pub profile_url: String,
    pub profile_picture: Option<VectorImage>,
    pub distance: Option<String>,
}

/// An organisation, a custom or an agent participant.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Named {
    pub name: Option<Text>,
    pub logo: Option<VectorImage>,
    pub image: Option<VectorImage>,
    pub profile_picture: Option<VectorImage>,
}

impl Participant {
    /// The participant's ID: the profile ID for members, the URN's last part otherwise.
    pub fn id(&self) -> String {
        super::urn::profile_id(&self.entity_urn)
    }

    pub fn name(&self) -> String {
        let t = &self.participant_type;
        if let Some(m) = &t.member {
            let first = m.first_name.as_ref().map(|x| x.text.trim()).unwrap_or("");
            let last = m.last_name.as_ref().map(|x| x.text.trim()).unwrap_or("");
            return format!("{first} {last}").trim().to_string();
        }
        [&t.organization, &t.custom, &t.agent].into_iter().flatten().find_map(|n| n.name.as_ref().map(|x| x.text.trim().to_string())).unwrap_or_default()
    }

    pub fn picture(&self) -> Option<String> {
        let t = &self.participant_type;
        if let Some(m) = &t.member {
            return m.profile_picture.as_ref().and_then(VectorImage::best_url);
        }
        [&t.organization, &t.custom, &t.agent].into_iter().flatten().find_map(|n| [&n.logo, &n.image, &n.profile_picture].into_iter().flatten().find_map(VectorImage::best_url))
    }

    /// A first-degree connection (None: not a member, or unknown).
    pub fn connection(&self) -> Option<bool> {
        let d = self.participant_type.member.as_ref()?.distance.as_deref().filter(|d| !d.is_empty())?;
        Some(d == "DISTANCE_1")
    }
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct DisabledFeature {
    #[serde(deserialize_with = "nd")]
    pub disabled_feature: String,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Conversation {
    #[serde(deserialize_with = "nd")]
    pub entity_urn: String,
    pub title: Option<String>,
    /// None (as for the categories and the features off): not in this update, not "no".
    pub group_chat: Option<bool>,
    #[serde(deserialize_with = "nd")]
    pub last_activity_at: i64,
    #[serde(deserialize_with = "nd")]
    pub last_read_at: i64,
    pub read: Option<bool>,
    pub notification_status: Option<String>,
    pub categories: Option<Vec<String>>,
    pub state: Option<String>,
    pub disabled_features: Option<Vec<DisabledFeature>>,
    #[serde(deserialize_with = "nd")]
    pub conversation_participants: Vec<Participant>,
    #[serde(deserialize_with = "nd")]
    pub messages: Collection,
}

impl Conversation {
    pub fn has_category(&self, c: &str) -> bool {
        self.categories.iter().flatten().any(|x| x == c)
    }

    pub fn messages(&self) -> Vec<Message> {
        self.messages.parse()
    }
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ReactionSummary {
    #[serde(deserialize_with = "nd")]
    pub emoji: String,
    #[serde(deserialize_with = "nd")]
    pub count: i64,
    #[serde(deserialize_with = "nd")]
    pub first_reacted_at: i64,
    #[serde(deserialize_with = "nd")]
    pub viewer_reacted: bool,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Message {
    #[serde(deserialize_with = "nd")]
    pub entity_urn: String,
    #[serde(deserialize_with = "nd")]
    pub delivered_at: i64,
    pub sender: Option<Participant>,
    pub body: Option<Text>,
    pub subject: Option<String>,
    pub message_body_render_format: Option<String>,
    pub conversation: Option<Box<Conversation>>,
    pub conversation_urn: Option<String>,
    #[serde(deserialize_with = "nd")]
    pub render_content: Vec<RenderContent>,
    pub render_content_fallback_text: Option<String>,
    /// None: not said (the reactions known here stay); empty: none left.
    pub reaction_summaries: Option<Vec<ReactionSummary>>,
    pub origin_token: Option<String>,
}

impl Message {
    /// The conversation the message is in, whichever way the answer names it.
    pub fn conv_urn(&self) -> String {
        if let Some(c) = self.conversation_urn.as_ref().filter(|c| !c.is_empty()) {
            return c.clone();
        }
        self.conversation.as_ref().map(|c| c.entity_urn.clone()).unwrap_or_default()
    }

    pub fn text(&self) -> String {
        self.body.as_ref().map(|b| b.text.clone()).unwrap_or_default()
    }

    pub fn format(&self) -> &str {
        self.message_body_render_format.as_deref().unwrap_or("DEFAULT")
    }

    pub fn sender_id(&self) -> String {
        self.sender.as_ref().map(Participant::id).unwrap_or_default()
    }
}

/// One rich part of a message: exactly one of these is set (none for kinds not known here).
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct RenderContent {
    pub vector_image: Option<VectorImage>,
    pub file: Option<FileContent>,
    pub audio: Option<AudioContent>,
    pub video: Option<VideoContent>,
    pub external_media: Option<ExternalMedia>,
    pub replied_message_content: Option<Replied>,
    pub forwarded_message_content: Option<Forwarded>,
    pub host_urn_data: Option<HostUrn>,
    pub away_message: Option<Away>,
    pub call_message_content: Option<Call>,
    pub video_meeting: Option<Value>,
    pub unavailable_content: Option<Unavailable>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct FileContent {
    #[serde(deserialize_with = "nd")]
    pub asset_urn: String,
    #[serde(deserialize_with = "nd")]
    pub byte_size: i64,
    #[serde(deserialize_with = "nd")]
    pub media_type: String,
    #[serde(deserialize_with = "nd")]
    pub name: String,
    #[serde(deserialize_with = "nd")]
    pub url: String,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct AudioContent {
    #[serde(deserialize_with = "nd")]
    pub url: String,
    #[serde(deserialize_with = "nd")]
    pub duration: i64,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct VideoContent {
    #[serde(deserialize_with = "nd")]
    pub progressive_streams: Vec<Stream>,
    pub thumbnail: Option<VectorImage>,
    #[serde(deserialize_with = "nd")]
    pub duration: i64,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Stream {
    #[serde(deserialize_with = "nd")]
    pub streaming_locations: Vec<Location>,
    #[serde(deserialize_with = "nd")]
    pub size: i64,
    #[serde(deserialize_with = "nd")]
    pub width: i64,
    #[serde(deserialize_with = "nd")]
    pub height: i64,
    pub media_type: Option<String>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Location {
    #[serde(deserialize_with = "nd")]
    pub url: String,
}

impl VideoContent {
    /// The first location with a link, with its stream's size and dimensions.
    pub fn stream(&self) -> Option<(&str, &Stream)> {
        self.progressive_streams.iter().find_map(|s| Some((s.streaming_locations.iter().map(|l| l.url.as_str()).find(|u| !u.is_empty())?, s)))
    }
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ExternalMedia {
    pub media: Option<ExternalImage>,
    pub preview_media: Option<ExternalImage>,
    pub title: Option<String>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ExternalImage {
    #[serde(deserialize_with = "nd")]
    pub url: String,
    #[serde(deserialize_with = "nd")]
    pub original_width: i64,
    #[serde(deserialize_with = "nd")]
    pub original_height: i64,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Replied {
    pub original_message: Option<Box<Message>>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Forwarded {
    pub forwarded_body: Option<Text>,
    pub original_sender: Option<Participant>,
    pub footer_text: Option<Text>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct HostUrn {
    #[serde(rename = "type", deserialize_with = "nd")]
    pub kind: String,
    #[serde(deserialize_with = "nd")]
    pub host_urn: String,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Away {
    pub text: Option<Text>,
    pub footer_text: Option<Text>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Call {
    #[serde(deserialize_with = "nd")]
    pub call_status: String,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Unavailable {
    pub unavailable_reason: Option<Text>,
}

/// A Rest.li collection: its metadata (cursors, tokens) and its elements, read one by one.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct Collection {
    #[serde(deserialize_with = "nd")]
    pub metadata: Value,
    #[serde(deserialize_with = "nd")]
    pub elements: Vec<Value>,
}

impl Collection {
    /// The elements that read as `T` (the others are logged and skipped).
    pub fn parse<T: for<'de> Deserialize<'de>>(&self) -> Vec<T> {
        self.elements
            .iter()
            .filter_map(|e| match serde_json::from_value::<T>(e.clone()) {
                Ok(t) => Some(t),
                Err(err) => {
                    log::info!("linkedin: an element not read: {err}");
                    None
                }
            })
            .collect()
    }

    pub fn meta_str(&self, key: &str) -> Option<String> {
        self.metadata.get(key)?.as_str().filter(|s| !s.is_empty()).map(str::to_string)
    }
}

/// The URN of something given either as a URN string or as an object with `entityUrn`.
pub fn urn_of(v: &Value) -> Option<String> {
    match v {
        Value::String(s) if !s.is_empty() => Some(s.clone()),
        Value::Object(o) => o.get("entityUrn").and_then(Value::as_str).filter(|s| !s.is_empty()).map(str::to_string),
        _ => None,
    }
}

/// `GET /voyager/api/me`: (profile ID, name, picture URL).
pub fn parse_me(v: &Value) -> Option<(String, String, Option<String>)> {
    let p = v.get("miniProfile").or_else(|| v.pointer("/data/miniProfile")).unwrap_or(v);
    let urn = p.get("entityUrn").or_else(|| p.get("dashEntityUrn")).and_then(Value::as_str)?;
    let id = super::urn::profile_id(urn);
    if id.is_empty() {
        return None;
    }
    let s = |k: &str| p.get(k).and_then(Value::as_str).unwrap_or("").trim().to_string();
    let name = format!("{} {}", s("firstName"), s("lastName")).trim().to_string();
    let pic = p
        .pointer("/picture/com.linkedin.common.VectorImage")
        .or_else(|| p.get("picture"))
        .and_then(|i| serde_json::from_value::<VectorImage>(i.clone()).ok())
        .and_then(|i| i.best_url());
    Some((id, name, pic))
}

/// A person found by the messaging search.
#[derive(Debug, Clone, PartialEq)]
pub struct Found {
    pub id: String,
    pub name: String,
    pub picture: Option<String>,
}

/// The people of a messaging search answer (normalized JSON): its `included` profiles; group
/// threads and other kinds it also lists are left out.
pub fn parse_typeahead(v: &Value) -> Vec<Found> {
    let mut out: Vec<Found> = vec![];
    for p in v.get("included").and_then(Value::as_array).into_iter().flatten() {
        if p["$type"] != "com.linkedin.voyager.dash.identity.profile.Profile" {
            continue;
        }
        let id = p["entityUrn"].as_str().map(super::urn::profile_id).unwrap_or_default();
        if id.is_empty() || out.iter().any(|f| f.id == id) {
            continue;
        }
        let s = |k: &str| p[k].as_str().unwrap_or("").trim().to_string();
        let name = format!("{} {}", s("firstName"), s("lastName")).trim().to_string();
        let picture = p
            .pointer("/profilePicture/displayImageReferenceResolutionResult/vectorImage")
            .and_then(|i| serde_json::from_value::<VectorImage>(i.clone()).ok())
            .and_then(|i| i.best_url());
        out.push(Found { id, name, picture });
    }
    out
}

/// Letters, digits, `-` and `_`: what a profile ID is made of.
pub fn is_profile_id(id: &str) -> bool {
    !id.is_empty() && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

/// The members the user blocked (settings' block list): their profile IDs. None when the answer
/// isn't a block list or names someone oddly (nothing is decided from a doubtful list).
pub fn parse_block_list(v: &Value) -> Option<Vec<String>> {
    let elements = v.get("elements")?.as_array()?;
    elements.iter().map(|e| e["memberIdentifier"].as_str().filter(|id| is_profile_id(id)).map(str::to_string)).collect()
}

/// The numeric member ID of a profile (`urn:li:member:<n>`), as the profile lookup answers it;
/// only when the answer is about that very profile.
pub fn member_id_of(v: &Value, profile_id: &str) -> Option<String> {
    let elements = v.get("elements")?.as_array()?;
    let [one] = elements.as_slice() else { return None };
    if one["entityUrn"].as_str()? != super::urn::profile(profile_id) {
        return None;
    }
    let id = one["objectUrn"].as_str()?.strip_prefix("urn:li:member:")?;
    (!id.is_empty() && !id.starts_with('0') && id.chars().all(|c| c.is_ascii_digit())).then(|| id.to_string())
}

#[cfg(test)]
mod vector_image_tests {
    use super::*;

    #[test]
    fn a_whole_private_link_without_artifacts_is_the_image() {
        let v: VectorImage = serde_json::from_value(serde_json::json!({
            "rootUrl": "https://www.linkedin.com/dms/prv/image/v2/D4E/messaging-image_1/0?e=1&v=beta&t=x", "artifacts": [] })).unwrap();
        assert_eq!(v.best(), Some(("https://www.linkedin.com/dms/prv/image/v2/D4E/messaging-image_1/0?e=1&v=beta&t=x".into(), 0, 0)));
        let prefix: VectorImage = serde_json::from_value(serde_json::json!({ "rootUrl": "https://media.licdn.com/dms/image/v2/ABC/", "artifacts": [] })).unwrap();
        assert_eq!(prefix.best(), None);
    }

    #[test]
    fn the_search_reads_its_profiles_only() {
        let v = serde_json::json!({ "data": {}, "included": [
            { "$type": "com.linkedin.voyager.dash.identity.profile.Profile", "entityUrn": "urn:li:fsd_profile:ACoAAada", "firstName": "Ada", "lastName": "Lovelace",
              "profilePicture": { "displayImageReferenceResolutionResult": { "vectorImage": {
                  "rootUrl": "https://media.licdn.com/dms/image/v2/P/", "artifacts": [ { "width": 100, "height": 100, "fileIdentifyingUrlPathSegment": "100_100/p" } ] } } } },
            { "$type": "com.linkedin.messenger.Conversation", "entityUrn": "urn:li:msg_conversation:(urn:li:fsd_profile:ACoAAme,2-x)" },
            { "$type": "com.linkedin.voyager.dash.identity.profile.Profile", "entityUrn": "urn:li:fsd_profile:ACoAAbob", "firstName": "Bob", "lastName": null, "profilePicture": null },
            { "$type": "com.linkedin.voyager.dash.identity.profile.Profile", "entityUrn": "urn:li:fsd_profile:ACoAAada", "firstName": "Ada" }
        ] });
        let found = parse_typeahead(&v);
        assert_eq!(found, vec![
            Found { id: "ACoAAada".into(), name: "Ada Lovelace".into(), picture: Some("https://media.licdn.com/dms/image/v2/P/100_100/p".into()) },
            Found { id: "ACoAAbob".into(), name: "Bob".into(), picture: None },
        ]);
        assert!(parse_typeahead(&serde_json::json!({})).is_empty());
    }

    #[test]
    fn block_lists_and_member_ids_are_checked() {
        let list = serde_json::json!({ "elements": [ { "memberIdentifier": "ACoAAada" }, { "memberIdentifier": "ACoAA-b_c" } ], "paging": { "total": 2 } });
        assert_eq!(parse_block_list(&list), Some(vec!["ACoAAada".to_string(), "ACoAA-b_c".to_string()]));
        assert_eq!(parse_block_list(&serde_json::json!({ "elements": [] })), Some(vec![]));
        assert_eq!(parse_block_list(&serde_json::json!({ "elements": [ { "memberIdentifier": "../x" } ] })), None);
        assert_eq!(parse_block_list(&serde_json::json!({})), None);
        let profile = serde_json::json!({ "elements": [ { "entityUrn": "urn:li:fsd_profile:ACoAAada", "objectUrn": "urn:li:member:12345" } ] });
        assert_eq!(member_id_of(&profile, "ACoAAada").as_deref(), Some("12345"));
        assert_eq!(member_id_of(&profile, "ACoAAbob"), None, "another profile's answer");
        let odd = serde_json::json!({ "elements": [ { "entityUrn": "urn:li:fsd_profile:ACoAAada", "objectUrn": "urn:li:company:1" } ] });
        assert_eq!(member_id_of(&odd, "ACoAAada"), None);
        let two = serde_json::json!({ "elements": [ profile["elements"][0].clone(), profile["elements"][0].clone() ] });
        assert_eq!(member_id_of(&two, "ACoAAada"), None);
    }
}
