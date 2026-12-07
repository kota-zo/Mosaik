CREATE TABLE IF NOT EXISTS room (
	room_id      TEXT PRIMARY KEY,
	network      TEXT NOT NULL,
	login_id     TEXT NOT NULL DEFAULT '',
	portal_id    TEXT NOT NULL DEFAULT '',
	kind         TEXT NOT NULL DEFAULT 'chat',  -- chat, space, management
	is_dm        INTEGER NOT NULL DEFAULT 0,
	name         TEXT NOT NULL DEFAULT '',
	topic        TEXT NOT NULL DEFAULT '',
	avatar       TEXT NOT NULL DEFAULT '',
	parent       TEXT NOT NULL DEFAULT '',
	created_ts   INTEGER NOT NULL,
	last_ts      INTEGER NOT NULL DEFAULT 0,
	last_event   TEXT NOT NULL DEFAULT '',
	unread       INTEGER NOT NULL DEFAULT 0,
	marked_unread INTEGER NOT NULL DEFAULT 0,
	muted_until  INTEGER NOT NULL DEFAULT 0,
	tags         TEXT NOT NULL DEFAULT '[]',
	read_upto_ts INTEGER NOT NULL DEFAULT 0
);
CREATE TABLE IF NOT EXISTS member (
	room_id     TEXT NOT NULL,
	user_id     TEXT NOT NULL,
	membership  TEXT NOT NULL,
	displayname TEXT NOT NULL DEFAULT '',
	avatar      TEXT NOT NULL DEFAULT '',
	PRIMARY KEY (room_id, user_id)
);
CREATE TABLE IF NOT EXISTS profile (
	user_id     TEXT PRIMARY KEY,
	displayname TEXT NOT NULL DEFAULT '',
	avatar      TEXT NOT NULL DEFAULT '',
	extra       TEXT NOT NULL DEFAULT '{}'
);
CREATE TABLE IF NOT EXISTS event (
	event_id    TEXT PRIMARY KEY,
	room_id     TEXT NOT NULL,
	sender      TEXT NOT NULL,
	type        TEXT NOT NULL,
	state_key   TEXT,
	content     TEXT NOT NULL,
	ts          INTEGER NOT NULL,
	edited_ts   INTEGER NOT NULL DEFAULT 0,
	redacted    INTEGER NOT NULL DEFAULT 0,
	status      TEXT NOT NULL DEFAULT '',     -- '', pending, sent, failed (outgoing only)
	status_msg  TEXT NOT NULL DEFAULT '',
	stream_order INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX IF NOT EXISTS event_room_ts ON event (room_id, ts);
CREATE TABLE IF NOT EXISTS reaction (
	event_id  TEXT PRIMARY KEY,
	room_id   TEXT NOT NULL,
	target    TEXT NOT NULL,
	sender    TEXT NOT NULL,
	key       TEXT NOT NULL,
	ts        INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS reaction_target ON reaction (target);
CREATE TABLE IF NOT EXISTS receipt (
	room_id  TEXT NOT NULL,
	user_id  TEXT NOT NULL,
	event_id TEXT NOT NULL,
	ts       INTEGER NOT NULL,
	PRIMARY KEY (room_id, user_id)
);
-- What other people deleted, kept for premium's "keep deleted messages".
CREATE TABLE IF NOT EXISTS deleted_kept (
	event_id TEXT PRIMARY KEY,
	content  TEXT NOT NULL,
	ts       INTEGER NOT NULL
);
-- A chat's own choice for one of the app's settings ("notify", "keep_deleted", ...): 1 on,
-- 0 off; no row means the chat follows the app's setting.
CREATE TABLE IF NOT EXISTS chat_setting (
	room_id TEXT NOT NULL,
	key     TEXT NOT NULL,
	value   INTEGER NOT NULL,
	ts      INTEGER NOT NULL,
	PRIMARY KEY (room_id, key)
);
CREATE TABLE IF NOT EXISTS status_seen (
	event_id TEXT PRIMARY KEY
);
CREATE TABLE IF NOT EXISTS setting (
	key   TEXT PRIMARY KEY,
	value TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS scheduled (
	id       INTEGER PRIMARY KEY AUTOINCREMENT,
	room_id  TEXT NOT NULL,
	kind     TEXT NOT NULL,          -- text, file
	body     TEXT NOT NULL DEFAULT '',
	path     TEXT NOT NULL DEFAULT '',
	reply_to TEXT NOT NULL DEFAULT '',
	send_at  INTEGER NOT NULL,       -- Unix ms
	created  INTEGER NOT NULL,
	state    TEXT NOT NULL DEFAULT 'waiting', -- waiting, sent, failed
	error    TEXT NOT NULL DEFAULT '',
	event_id TEXT NOT NULL DEFAULT ''
);
CREATE INDEX IF NOT EXISTS scheduled_due ON scheduled (state, send_at);
CREATE TABLE IF NOT EXISTS starred (
	event_id TEXT PRIMARY KEY,
	room_id  TEXT NOT NULL,
	ts       INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS hidden (
	event_id TEXT PRIMARY KEY
);
CREATE TABLE IF NOT EXISTS draft (
	room_id TEXT PRIMARY KEY,
	text    TEXT NOT NULL,
	ts      INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS seen_local (
	item_id TEXT PRIMARY KEY
);
CREATE TABLE IF NOT EXISTS media (
	uri       TEXT PRIMARY KEY,
	path      TEXT NOT NULL,
	mime      TEXT NOT NULL DEFAULT '',
	file_name TEXT NOT NULL DEFAULT '',
	size      INTEGER NOT NULL DEFAULT 0
);

-- When each person received, read or played one of our messages (the first time), for its info.
CREATE TABLE IF NOT EXISTS msg_receipt (
    event_id TEXT NOT NULL,
    user_id TEXT NOT NULL,
    kind TEXT NOT NULL,
    ts INTEGER NOT NULL,
    PRIMARY KEY (event_id, user_id, kind)
);
