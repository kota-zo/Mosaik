#!/usr/bin/env python3
"""Generates mosaik-mcp's catalog of the engine: every method the apps can call, in a tree of
topics, with its arguments and the doc comment the engine gives it.

Reads rust/omnicore/src with desktop/tools/gen-bridge.py's own parser (the same methods as
dispatch.rs) and writes rust/mosaik-mcp/catalog.json, which the binary embeds. Agents walk the
tree with the `explore` tool: a topic at a time, so they never load all of it.

Run it after changing the engine's API (with desktop/tools/gen-bridge.py). It fails when a
method has no topic: give it one below.
"""

from __future__ import annotations

import importlib.util
import json
import re
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[3]
OUT = ROOT / "rust" / "mosaik-mcp" / "catalog.json"

spec = importlib.util.spec_from_file_location("gen_bridge", ROOT / "desktop" / "tools" / "gen-bridge.py")
gb = importlib.util.module_from_spec(spec)
spec.loader.exec_module(gb)

# The tree: topic path → (title, what it holds). A method goes to the first rule that matches.
TOPICS = {
    "accounts": ("Accounts and networks", "Networks, sign-in steps, accounts, your own profile, connections."),
    "chats": ("Chats", "Listing, opening, organising chats: archive, mute, pin, read state, drafts, requests, export."),
    "messages": ("Messages", "Reading and sending: text, files, voice, stickers, GIFs, locations, contacts; edit, delete, react, forward."),
    "search": ("Search and people", "Search chats, messages and people; contacts; voice-note transcripts."),
    "groups": ("Groups and communities", "Create groups, names, pictures, members, invite links, Telegram topics."),
    "polls": ("Polls and events", "Polls (create, vote, results) and WhatsApp events."),
    "schedule": ("Scheduling and reminders", "Messages sent later, reminders, follow-ups (who is waiting for an answer)."),
    "stories": ("Statuses and stories", "WhatsApp statuses, posting stories on several networks. Instagram's own stories are in instagram/stories."),
    "privacy": ("Privacy", "Ghost mode (no read receipts / typing / online). The Mosaik app also keeps a private space, chat locks and link cleaning, not in mosaik-mcp."),
    "calls": ("Calls", "Voice and video calls (sound and video need the Mosaik app: agents can start, answer, decline)."),
    "instagram": ("Instagram", "Instagram beyond DMs."),
    "instagram/profiles": ("Profiles and follows", "Profiles, followers, following, follow requests, unfollow in bulk."),
    "instagram/posts": ("Posts, reels, comments", "Posts and reels: read, like, comment, publish, repost."),
    "instagram/stories": ("Stories, notes, highlights", "Stories (see, like, answer polls, post), notes, highlights."),
    "tiktok": ("TikTok", "Feeds, profiles, videos, comments."),
    "discord": ("Discord", "Slash commands, bot buttons/menus/forms, stickers, voice channels."),
    "snapchat": ("Snapchat", "Snaps, saving messages, auto-save, friends' stories, the network's terms (read only)."),
    "whatsapp": ("WhatsApp extras", "Group invites, business answers, view-once."),
    "sms": ("SMS", "SMS on the Android phone (not on computers)."),
    "media": ("Media and stickers", "Files of messages, media of a chat, stickers, sticker packs."),
    "app": ("Mosaik app internals", "The apps' own settings and diagnostics: rarely useful to agents."),
}

EXACT = {
    "accounts": "networks network_capabilities start_login submit_login wait_login cancel_login logout default_account set_default_account set_network_paused reset_connections my_profile set_my_name set_my_about set_my_avatar presence set_locale set_telegram_app start stop".split(),
    "chats": "hide_chat_here list_rooms get_room room_info starred set_archived set_muted set_pinned set_marked_unread set_starred delete_chat export_chat chat_settings set_chat_setting set_disappearing set_blocked draft set_draft mark_read mark_read_here mark_read_network set_typing set_viewing accept_request start_chat start_chat_as direct_room suggest suggest_network chat_theme set_link_previews link_previews".split(),
    "messages": "event_room timeline messages_of request_history message_info send_text send_text_mentions send_file send_file_reply send_voice send_voice_reply slack_reply_in_channel send_gif send_location send_live_location move_live_location stop_live_location send_contact forward_message edit redact react resend hide_message send_view_once view_once_open view_once_closed".split(),
    "search": "profile_photo search search_inbox search_messages search_messages_from search_users search_users_as contacts contacts_as transcript transcribe transcribe_release transcribe_supported set_transcript forget_transcripts".split(),
    "groups": "create_group create_group_as slack_channels slack_join_channel slack_create_channel set_room_name set_room_topic set_room_avatar set_membership invite_link create_topic wa_join_invite wa_join_link whatsapp_send_group_invite".split(),
    "polls": "create_poll send_poll close_poll poll_state poll_voters poll_votes refresh_poll vote_poll whatsapp_send_event whatsapp_answer_event".split(),
    "schedule": "send_due schedule_message scheduled edit_scheduled cancel_scheduled send_due_now next_scheduled reminder_add reminder_remove reminder_take reminders follow_ups".split(),
    "stories": "statuses post_whats_app_status mark_status_seen post_story story_targets".split(),
    "privacy": "ghost set_ghost room_ghost set_room_ghost chat_locks set_chat_lock".split(),
    "whatsapp": "whatsapp_answer_business".split(),
    "media": "media_cached media_path media_export room_media room_media_from purge_media recent_stickers send_sticker add_my_sticker import_sticker_pack remove_sticker sticker_packs".split(),
    "app": "has_premium labs set_lab erase_collected seed_demo send_report server_popups set_shared_prefs track_analytics activity_stats keeper_busy".split(),
}

PREFIX = [
    ("private_", "privacy"), ("set_private_", "privacy"), ("shield_", "privacy"),
    ("call_", "calls"), ("set_call_", "calls"), ("start_call", "calls"), ("start_video_call", "calls"), ("answer_call", "calls"), ("decline_call", "calls"),
    ("instagram_story", "instagram/stories"), ("instagram_highlights", "instagram/stories"), ("instagram_notes", "instagram/stories"),
    ("instagram_set_note", "instagram/stories"), ("instagram_delete_note", "instagram/stories"), ("instagram_post_story", "instagram/stories"),
    ("instagram_stories", "instagram/stories"), ("instagram_music", "instagram/stories"), ("instagram_mention_search", "instagram/stories"),
    ("instagram_post", "instagram/posts"), ("instagram_comment", "instagram/posts"), ("instagram_like", "instagram/posts"), ("instagram_likers", "instagram/posts"),
    ("instagram_delete", "instagram/posts"), ("instagram_media", "instagram/posts"), ("instagram_reels", "instagram/posts"), ("instagram_repost", "instagram/posts"),
    ("instagram_unrepost", "instagram/posts"), ("instagram_audio", "instagram/posts"),
    ("instagram_", "instagram/profiles"),
    ("tiktok_", "tiktok"), ("discord_", "discord"),
    ("snap", "snapchat"), ("send_snap", "snapchat"), ("set_snap_", "snapchat"),
    ("whatsapp_", "whatsapp"), ("sms_", "sms"),
    ("premium_", "app"), ("referral_", "app"), ("paid_", "app"), ("set_paid_", "app"), ("send_paid_", "app"), ("link_", "app"),
]

# Docs for the methods the engine leaves without a doc comment. Chat ids are `room_id`,
# message ids `event_id`; timestamps are milliseconds since 1970; "" picks the default account.
DOCS = {
    "answer_call": "Answers an incoming call (`id` from the call event).",
    "cancel_login": "Stops a sign-in in progress.",
    "cancel_scheduled": "Cancels a scheduled message (`id` from `scheduled`).",
    "create_group": "Creates a group: `participants_json` is a JSON array of user ids (from search_users / contacts). Returns the new chat.",
    "direct_room": "The one-to-one chat with a user id (from a group's members), created if needed.",
    "draft": "The unsent draft of a chat.",
    "edit": "Changes the text of one of your messages (where the network allows it).",
    "edit_scheduled": "Changes a scheduled message's text and time (`send_at_ms`).",
    "export_chat": "The whole chat as text, for keeping or summarising.",
    "search_users": "Known people matching the text; on WhatsApp a phone number is also looked up. On Instagram the first 5 say can_message (false: their profile has no Message button for you; start_chat refuses them).",
    "instagram_comment": "Writes a comment on a post, or a reply to one of its comments ([reply_to] its ID); returns the new comment (same fields as `instagram_comments`). Posts a comment under a post or reel (reply_to: a comment's id, or \"\").",
    "request_history": "Asks the network for the messages before the oldest one kept here (in the background; WhatsApp asks the phone, which must be online). Read the chat again after a few seconds.",
    "whatsapp_check_numbers": "Which phone numbers (with their country code) have WhatsApp, 50 at most a call: [{phone, on_whatsapp, jid}]. Nothing is sent to them.",
    "instagram_edit_profile": "Changes your Instagram profile: changes_json with any of name, username, biography (150 characters), website; the rest stays.",
    "ghost": "The ghost-mode settings: {read, typing, online, stories, view_once} (Plus/Premium).",
    "hide_message": "Hides a message here only (the others still see it).",
    "instagram_answer_follow": "Accepts (`approve` true) or refuses a follow request.",
    "instagram_delete_note": "Deletes your Instagram note.",
    "instagram_follow_requests": "The people asking to follow you (private account).",
    "instagram_highlights": "A user's story highlights.",
    "instagram_notes": "The notes of the people you follow (the bubbles above the DMs).",
    "instagram_posts": "A user's posts, a page at a time (`next`: the cursor of the previous page, \"\" first).",
    "instagram_profile": "A user's profile: name, bio, counts, whether you follow each other.",
    "instagram_set_note": "Posts your Instagram note (short text above the DMs).",
    "instagram_story_like": "Likes (or unlikes) a story item (`media_pk`).",
    "list_rooms": "The chats, newest activity first (`network` \"\" for all, `limit` 0 for 200, `archived`).",
    "mark_read": "Marks a chat read and sends the read receipt (`event_id` may be \"\").",
    "mark_read_here": "Marks a chat read on this computer only: no read receipt is sent.",
    "mark_status_seen": "Marks a status/story seen (`tell_sender` false: only here).",
    "my_profile": "Your own profile on a network: name, about, picture.",
    "network_capabilities": "What a network supports here (mute, groups, polls, block, delete…).",
    "networks": "Every network, its accounts and their state, and its sign-in methods (`flows`).",
    "next_scheduled": "When the next scheduled message is due.",
    "post_whats_app_status": "Posts a WhatsApp status: text on a colour (`bg_argb`, e.g. 4283215696) or a photo/video (`path`; \"\" for text).",
    "premium_activate": "Activates a Premium licence key.",
    "premium_claim": "Finishes a Premium purchase.",
    "premium_forget": "Removes the Premium licence from this device.",
    "premium_status": "The plan (free, Plus, Premium) and its end.",
    "presence": "Whether the other person is online / last seen, and typing.",
    "react": "Reacts with an emoji (`key`); the same emoji again takes it back.",
    "redact": "Deletes one of your messages for everyone (where the network allows it).",
    "reminder_remove": "Removes a reminder.",
    "reset_connections": "Reconnects every network (after a network change).",
    "room_info": "A chat's details: members, description, settings, what can be done in it.",
    "room_media": "The media of a chat: `kind` media | files | audio | links; a page before `before_ts`.",
    "schedule_message": "Sends a message later (`send_at_ms`): text and/or a file (`path`, \"\" for none), optionally replying.",
    "scheduled": "The scheduled messages of a chat (\"\" for all).",
    "search": "Chats whose name matches, and messages containing the words.",
    "send_file": "Sends a file (photo, video, document) with an optional caption.",
    "send_gif": "Sends a GIF/MP4 as a GIF.",
    "send_location": "Sends a location (`lat`, `lon`, place `name`).",
    "send_sticker": "Sends a sticker (WebP/PNG file).",
    "send_text": "Sends a text (`reply_to`: a message id, or \"\").",
    "send_view_once": "Sends a photo/video that can be opened once.",
    "send_voice": "Sends a voice note (Ogg/Opus file; `waveform_json` may be \"[]\").",
    "set_archived": "Archives or unarchives a chat.",
    "set_blocked": "Blocks or unblocks the person of a chat.",
    "set_call_muted": "Mutes your microphone in a call.",
    "set_disappearing": "Disappearing messages: their lifetime in ms (0 turns them off).",
    "set_draft": "Keeps a draft in a chat (shown to the user in the app).",
    "set_ghost": "Changes ghost mode: JSON {read, typing, online, stories, view_once} (Plus/Premium).",
    "set_marked_unread": "Marks a chat unread (or not).",
    "set_membership": "Adds or removes a member: `membership` \"invite\" adds them, \"leave\" removes them (or, with your own id, leaves the group).",
    "set_muted": "Mutes a chat until a time in ms (-1: forever, 0: unmute).",
    "set_my_about": "Changes your about/bio text.",
    "set_my_avatar": "Changes your profile picture (image file).",
    "set_my_name": "Changes your display name.",
    "set_network_paused": "Pauses a network (disconnected, no notifications) or resumes it.",
    "set_pinned": "Pins or unpins a chat.",
    "set_room_avatar": "Changes a group's picture.",
    "set_room_name": "Renames a group.",
    "set_room_topic": "Changes a group's description.",
    "set_snap_auto_save": "Snapchat auto-save settings (JSON).",
    "set_starred": "Stars (`on`) a message, to find it again in `starred`.",
    "set_telegram_app": "Your own Telegram API ID and hash (my.telegram.org), for builds without one.",
    "set_typing": "Shows (or stops showing) \"typing…\" in a chat.",
    "sms_enabled": "Whether SMS are on (Android only).",
    "starred": "The starred messages of a chat (\"\" for all).",
    "start_call": "Starts a voice call (sound needs the Mosaik app).",
    "start_login": "Starts a sign-in (prefer the login_start tool).",
    "start_video_call": "Starts a video call (needs the Mosaik app).",
    "submit_login": "Gives a sign-in step's values (prefer login_continue).",
    "timeline": "The messages of a chat, newest first, before `before_ts` (0: the newest).",
    "transcribe_supported": "Whether voice notes can be transcribed on this device.",
}

# Never callable by agents: they would break this computer's data or the engine itself.
BLOCKED = {"send_due", "link_set_vault_key", "erase_collected", "seed_demo", "stop", "start", "set_shared_prefs",
           # Terms of service are read and accepted by the person, in the app.
           "snap_accept_terms"}


# Paid features, as the engine's docs name them (the engine itself refuses them on a plan
# without them: this only tells the agent before it tries).
PAID = {"set_ghost": "Plus (read/typing) or Premium (online, stories, view-once)", "ghost": "Plus or Premium",
        "follow_ups": "Plus", "set_room_ghost": "Plus or Premium", "room_ghost": "Plus or Premium"}


BODIES: dict[str, str] = {}


def body_of(name: str) -> str:
    """The method's own code (up to the next fn at the same depth), to see the plan it checks."""
    if not BODIES:
        for path in sorted(gb.SRC.glob("*.rs")):
            text = path.read_text()
            for m in re.finditer(r"\n    pub fn (\w+)\s*\(", text):
                end = re.search(r"\n    (pub(\(crate\))? )?fn \w+", text[m.end():])
                BODIES.setdefault(m.group(1), text[m.end(): m.end() + end.start() if end else len(text)])
    return BODIES.get(name, "")


def plan_of(name: str, doc: str) -> str | None:
    if name in PAID:
        return PAID[name]
    code = body_of(name)
    if "premium::privacy(" in code:
        return "Premium (Extra Privacy)"
    if "premium::premium(" in code:
        return "Plus or Premium" if "premium::plus(" in code else "Premium"
    if "premium::plus(" in code or "premium feature" in code:
        return "Plus"
    if name.startswith(("premium_", "referral_")):
        return None
    if re.search(r"\bPremium\b", doc) and re.search(r"\bPlus\b", doc):
        return "Plus or Premium"
    if re.search(r"(^|[.(] ?)Premium\b|\(Premium\)|Premium[.)]|: Premium", doc):
        return "Premium"
    if re.search(r"(^|[.(] ?)Plus\b|\(Plus\)|\bPlus[.)]", doc):
        return "Plus"
    return None


def topic(name: str) -> str | None:
    for t, names in EXACT.items():
        if name in names:
            return t
    for p, t in PREFIX:
        if name.startswith(p):
            return t
    return None


def main() -> int:
    seen = set()
    methods = {}
    for path in sorted(gb.SRC.glob("*.rs")):
        for body in gb.impl_blocks(path.read_text()):
            for sig, docs in gb.methods(body):
                p = gb.parse(sig)
                if not p:
                    continue
                name, params, ret = p
                if name in gb.SKIP or "@constructor" in docs or name in seen:
                    continue
                is_result, inner = gb.ret_kind(ret)
                if any(t not in gb.RS_ARG for _, t in params) or inner not in gb.RET_TS:
                    continue
                seen.add(name)
                doc = " ".join(d for d in docs if d != "@constructor")
                doc = re.sub(r"\s+", " ", doc).strip() or DOCS.get(name, "")
                t = topic(name)
                if t is None:
                    print(f"no topic for {name} ({path.name}): add it to tools/gen-catalog.py", file=sys.stderr)
                    return 1
                ty = {"String": "string", "bool": "boolean", "i64": "integer", "i32": "integer", "u32": "integer", "u64": "integer", "f64": "number"}
                methods[name] = {
                    "topic": t,
                    "args": [[n, ty[a]] for n, a in params],
                    "returns": {"()": "nothing", "String": "JSON text" if is_result else "text"}.get(inner, ty.get(inner, inner)),
                    "doc": doc,
                    **({"blocked": True} if name in BLOCKED else {}),
                    **({"plan": paid} if (paid := plan_of(name, doc)) else {}),
                }
    topics = {t: {"title": title, "summary": summary} for t, (title, summary) in TOPICS.items()}
    OUT.write_text(json.dumps({"topics": topics, "methods": dict(sorted(methods.items()))}, ensure_ascii=False, indent=1) + "\n")
    counts = {}
    for m in methods.values():
        counts[m["topic"]] = counts.get(m["topic"], 0) + 1
    print(f"{len(methods)} methods in {len(counts)} topics → {OUT.relative_to(ROOT)}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
