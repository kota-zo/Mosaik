// A small stand-in for the engine when the UI runs in a plain browser (`npm run dev` without
// Tauri): enough chats and messages to work on the screens. The app itself never uses it.

const now = Date.now();
const min = 60_000;

const rooms: any[] = [
  { id: "r1", network: "whatsapp", name: "Léa Martin", is_dm: true, last_ts: now - 3 * min, unread: 2, preview: "On se retrouve à 19h ?", online: true, pinned: true },
  { id: "r2", network: "instagram", name: "Road Trip 🚐", is_dm: false, last_ts: now - 25 * min, unread: 0, preview: "Hugo: trop bien les photos", preview_from: "Hugo" },
  { id: "r3", network: "telegram", name: "Maman", is_dm: true, last_ts: now - 2 * 60 * min, unread: 0, preview: "Bisous ❤️", preview_mine: true, preview_status: "sent", preview_read: true, pinned: true },
  { id: "r4", network: "discord", name: "général", server: "Les Copains", channel: "général", category: "Salons textuels", is_dm: false, last_ts: now - 5 * 60 * min, unread: 4, mention_unread: 1, preview: "Sam: @toi tu viens ce soir ?" },
  { id: "r5", network: "messenger", name: "Thomas Durand", is_dm: true, last_ts: now - 26 * 60 * min, unread: 0, preview: "Merci pour hier !" },
  { id: "r6", network: "signal", name: "Camille", is_dm: true, last_ts: now - 3 * 24 * 60 * min, unread: 0, preview: "📷 Photo" },
  { id: "r7", network: "snapchat", name: "Nina", is_dm: true, last_ts: now - 40 * min, unread: 1, snaps_new: 1, preview: "Snap" },
  { id: "r8", network: "tiktok", name: "Jules", is_dm: true, last_ts: now - 9 * 24 * 60 * min, unread: 0, preview: "😂😂😂" },
];

const messages: Record<string, any[]> = {
  r7: [
    { id: "n1", sender: "nina", sender_name: "Nina", mine: false, ts: now - 80 * min, content: { msgtype: "m.text", body: "Regarde ça 😂" } },
    { id: "n2", sender: "nina", sender_name: "Nina", mine: false, ts: now - 79 * min, content: { msgtype: "m.image", body: "", url: "", "com.omnichat.snap": { saved: true } } },
    { id: "n3", sender: "me", sender_name: "Vous", mine: true, ts: now - 60 * min, content: { msgtype: "m.image", body: "", "com.omnichat.snap": {}, "com.omnichat.view_once": "sent" } },
    { id: "n4", sender: "nina", sender_name: "Nina", mine: false, ts: now - 40 * min, content: { msgtype: "m.image", body: "", "com.omnichat.snap": { can_replay: false }, "com.omnichat.view_once": "viewed" } },
  ],
  r1: [
    { id: "m1", sender: "lea", sender_name: "Léa Martin", mine: false, ts: now - 50 * min, content: { msgtype: "m.text", body: "Coucou ! Tu as vu le film finalement ?" } },
    { id: "m2", sender: "me", sender_name: "Vous", mine: true, ts: now - 48 * min, content: { msgtype: "m.text", body: "Oui hier soir, j’ai adoré 🍿" }, status: "read", read: true },
    { id: "m3", sender: "me", sender_name: "Vous", mine: true, ts: now - 47 * min, content: { msgtype: "m.text", body: "La fin est incroyable, on en reparle" }, status: "read", read: true, reactions: [{ key: "❤️", count: 1, mine: false }] },
    { id: "m4", sender: "lea", sender_name: "Léa Martin", mine: false, ts: now - 5 * min, content: { msgtype: "m.text", body: "Carrément ! Tu es dispo ce soir ?", "m.relates_to": { "m.in_reply_to": { event_id: "m3" } } } },
    { id: "m5", sender: "lea", sender_name: "Léa Martin", mine: false, ts: now - 3 * min, content: { msgtype: "m.text", body: "On se retrouve à 19h ?" } },
  ],
};

const networks = [
  { id: "whatsapp", name: "WhatsApp", logins: [{ id: "33600000000", name: "Moi", state: "CONNECTED" }], flows: [{ id: "phone", name: "Pairing code", kind: "same_device", recommended: true, description: "Enter your number, then type the code in WhatsApp." }, { id: "qr", name: "QR code", kind: "other_device", description: "Scan the code with WhatsApp on your phone." }] },
  { id: "instagram", name: "Instagram", logins: [{ id: "ig1", name: "moi.insta", state: "CONNECTED" }], flows: [{ id: "cookies", name: "Username and password", kind: "same_device", recommended: true, description: "On Instagram's own page." }] },
  { id: "messenger", name: "Messenger", logins: [], flows: [{ id: "cookies", name: "Username and password", kind: "same_device", recommended: true, description: "On Messenger's own page." }] },
  { id: "telegram", name: "Telegram", logins: [{ id: "tg1", name: "Moi", state: "CONNECTED" }], flows: [{ id: "phone", name: "Phone number", kind: "same_device", recommended: true, description: "Your phone number, then the code Telegram sends." }] },
  { id: "discord", name: "Discord", logins: [{ id: "dc1", name: "moi#0001", state: "CONNECTED" }], flows: [] },
  { id: "snapchat", name: "Snapchat", logins: [{ id: "sc1", name: "Snapchat", state: "CONNECTED" }], flows: [] },
  { id: "tiktok", name: "TikTok", logins: [], flows: [] },
  { id: "linkedin", name: "LinkedIn", logins: [], flows: [{ id: "web", name: "Log in", kind: "web", recommended: true, description: "LinkedIn's own login page." }] },
  { id: "signal", name: "Signal", logins: [{ id: "sg1", name: "Moi", state: "CONNECTED" }], flows: [{ id: "qr", name: "QR code", kind: "other_device", recommended: true, description: "Scan with Signal on your phone." }] },
];

export function mockCall(method: string, args: Record<string, any>): unknown {
  switch (method) {
    case "networks":
      return JSON.stringify(networks);
    case "list_rooms":
      return JSON.stringify(rooms.filter((r) => !args.network || r.network === args.network));
    case "get_room":
      return JSON.stringify(rooms.find((r) => r.id === args.room_id) ?? {});
    case "timeline":
      return JSON.stringify(messages[args.room_id] ?? [{ id: "x", sender: "a", sender_name: "", mine: false, ts: now - 60 * min, content: { msgtype: "m.text", body: "…" } }]);
    case "room_info": {
      const r = rooms.find((x) => x.id === args.room_id) ?? {};
      return JSON.stringify({ ...r, topic: "", members: [{ id: "a", name: r.name }], caps: { mute: true, delete: true, block: true } });
    }
    case "my_profile":
      return JSON.stringify(args.network === "instagram" ? { login_id: "ig1", username: "moi.insta", name: "Moi" } : {});
    case "instagram_follows": {
      const names = args.kind === "followers" ? ["lea.m", "hugo_rt", "nina.snap", "camille.c", "jules.tt", "sam.dev"] : ["lea.m", "hugo_rt", "thomas.d", "maman", "nasa"];
      return JSON.stringify({ users: names.map((u) => ({ id: "u_" + u, username: u, full_name: u.split(/[._]/)[0].replace(/^./, (c) => c.toUpperCase()), pic: "" })), next: "" });
    }
    case "network_capabilities":
      return JSON.stringify({ mute: true, mark_unread: true, delete: true, polls: true, start_chat: true });
    case "send_text": {
      const m = { id: "s" + Date.now(), sender: "me", sender_name: "Vous", mine: true, ts: Date.now(), content: { msgtype: "m.text", body: args.text }, status: "sent" };
      (messages[args.room_id] ??= []).push(m);
      return m.id;
    }
    case "statuses":
    case "snapchat_stories":
    case "search":
    case "contacts":
    case "scheduled":
    case "starred":
    case "sticker_packs":
    case "recent_stickers":
    case "room_media":
      return "[]";
    case "story_targets":
      return JSON.stringify([
        { network: "instagram", network_name: "Instagram", login_id: "ig1", name: "moi.insta", default: true, supported: true, photo: true, video: true, text: false, music: true, mentions: true, close_friends: true, reason: "" },
        { network: "whatsapp", network_name: "WhatsApp", login_id: "33600000000", name: "Moi", default: true, supported: true, photo: true, video: true, text: true, music: false, mentions: false, close_friends: false, reason: "" },
        { network: "telegram", network_name: "Telegram", login_id: "tg1", name: "Moi", default: true, supported: true, photo: true, video: true, text: false, music: false, mentions: false, close_friends: false, reason: "" },
        { network: "snapchat", network_name: "Snapchat", login_id: "sc1", name: "Snapchat", default: true, supported: false, photo: false, video: false, text: false, music: false, mentions: false, close_friends: false, reason: "Not yet on Snapchat" },
      ]);
    case "instagram_music_suggestions":
    case "instagram_music_search":
      return JSON.stringify(
        ["Golden Hour", "Midnight City", "Blinding Lights", "Levitating"].map((title, i) => ({
          id: "t" + i, cluster_id: "c" + i, title, artist: ["JVKE", "M83", "The Weeknd", "Dua Lipa"][i], duration_ms: 200_000 + i * 9000,
          cover: "", preview: "", highlights: [30_000, 62_000], explicit: false, uses: `${(i + 1) * 120}k`, session: "s",
        })),
      );
    case "instagram_mention_search":
      return JSON.stringify([{ user_id: "u1", username: "lea.martin", name: "Léa Martin", pic: "" }, { user_id: "u2", username: "hugo_photo", name: "Hugo", pic: "" }]);
    case "instagram_stories":
      return JSON.stringify([
        { user_id: "u1", username: "lea.martin", name: "Léa Martin", pic: "", seen: false, login: "ig1" },
        { user_id: "u2", username: "hugo_photo", name: "Hugo", pic: "", seen: true, close_friends: true, login: "ig1" },
      ]);
    case "instagram_story_items":
      return JSON.stringify([
        {
          id: "st1", media_id: "1_1", ts: now - 60 * min, kind: "image", image: "", seen: false,
          music: { title: "Golden Hour", artist: "JVKE" },
          polls: [{ id: "9", question: "Ce soir ?", options: [{ text: "Ciné 🍿", count: 12 }, { text: "Resto 🍝", count: 8 }], vote: null, can_vote: true, x: 0.5, y: 0.6, w: 0.6, h: 0.2, r: 0 }],
          links: [{ url: "https://example.org", label: "example.org", kind: "link", x: 0.5, y: 0.82 }],
        },
      ]);
    case "instagram_story_poll_vote":
      return JSON.stringify([13, 8]);
    case "labs":
      return JSON.stringify({ messenger_backup: false, instagram_native: false });
    case "default_account":
      return networks.find((n) => n.id === args.network)?.logins[0]?.id ?? "";
    case "referral_status":
    case "premium_welcome":
      return JSON.stringify({
        code: "MOSA-1234", link: "https://mosaik.app/i/MOSA-1234", until: now + 20 * 24 * 60 * min, invited: false, validated: false,
        daysUsed: 4, pending: 1, ok: 2, earned: 10, capDays: 365, inviteeDays: 7, referrerDays: 5, welcomeDays: 3, programme: true,
        canEnterCode: true, terms: "https://mosaik.app/terms", needDays: 3, needNetworks: 1,
        friends: [{ days: 1, counted: false }, { days: 3, counted: true }, { days: 3, counted: true }],
      });
    case "premium_request":
      if (args.path === "/leaderboard" || args.path === "/leaderboard/me")
        return JSON.stringify({
          month: "2026-12", winners: 3, bonusDays: 30,
          topMonth: [{ rank: 1, name: "Zoé", n: 9, me: false }, { rank: 2, name: "Malik", n: 6, me: false }, { rank: 3, name: "", n: 2, me: true }],
          topAll: [{ rank: 1, name: "Zoé", n: 31, me: false }, { rank: 2, name: "Ana", n: 17, me: false }],
          lastMonth: { month: "2026-11", top: [{ rank: 1, name: "Ana", n: 8 }] },
          me: { name: "", show: false, listed: true, month: 2, all: 2, rankMonth: 3, rankAll: 12, won: [] },
        });
      return "{}";
    case "server_popups":
      return JSON.stringify({ popups: [] });
    case "snap_auto_save":
      return JSON.stringify({ on: false, text: true, photos: true, videos: true, audio: true, snaps: false, mine: true });
    case "room_ghost":
      return false;
    case "reminders":
      return JSON.stringify([{ id: 1, room: "r1", name: "Léa Martin", text: "Rappeler pour le film", at: now + 3 * 60 * min }]);
    case "ghost":
      return JSON.stringify({ read: false, typing: false, online: false, stories: false });
    case "premium_status":
      return JSON.stringify({ premium: false });
    case "draft":
      return "";
    case "presence":
      return "{}";
    default:
      return method.startsWith("set_") || method.startsWith("mark_") ? null : "";
  }
}

export function mockShell(cmd: string, _args: Record<string, unknown>): unknown {
  if (cmd === "engine_status") return "";
  if (cmd === "engine_methods") return [];
  return null;
}

export function mockChanges(_deliver: (raw: string) => void) {
  /* no live changes in the demo */
}
