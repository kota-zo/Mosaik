// Polls as the engine gives them (`poll_state`, engine_poll.rs), the same for every network,
// and what the screens do with them: the Android app's Polls.kt, line for line. What a
// network allows comes with the poll (`can`) and with the chat's caps (`limits`), so the
// screens never offer what the network would refuse. No imports: tests run it as it is.

export interface PollVoter {
  id: string;
  name: string;
  me: boolean;
}

export interface PollAnswer {
  id: string;
  text: string;
  /** An emoji before the answer (Discord): the character, or a picture for a server's own. */
  emoji?: { name?: string; url?: string } | null;
  count: number;
  mine: boolean;
  /** A quiz's right answer, once known. */
  correct?: boolean | null;
  voters: PollVoter[];
}

export interface PollCan {
  vote: boolean;
  change: boolean;
  retract: boolean;
  close: boolean;
  voters: boolean;
}

export interface PollState {
  question: string;
  answers: PollAnswer[];
  multiple: boolean;
  closed: boolean;
  quiz: boolean;
  /** People who voted (Telegram and Instagram count them; elsewhere, those whose vote is known). */
  total: number;
  mine: string[];
  /** Whether the names of who voted are known. */
  voters_known: boolean;
  /** When it ends by itself (Discord), ms; null when it doesn't. */
  expires: number | null;
  network: string;
  /** The user made it. */
  mine_poll: boolean;
  can: PollCan;
}

/** What a network's polls allow (the chat's `caps.poll`, polls.rs `caps`). */
export interface PollLimits {
  create?: boolean;
  multiple?: boolean;
  /** Several answers can always be chosen (Messenger). */
  multiple_only?: boolean;
  quiz?: boolean;
  /** Voters' names shown to everyone, a choice when making it (Telegram). */
  public_choice?: boolean;
  max_options?: number;
  max_question?: number;
  max_option?: number;
  /** How long it may last, in hours (Discord); none when it doesn't end by itself. */
  durations?: number[];
  /** An emoji per answer (Discord). */
  emoji?: boolean;
}

/** A poll to make (engine_poll.rs `create_poll`). */
export interface NewPoll {
  question: string;
  answers: string[];
  multiple: boolean;
  /** A quiz's right answer (its place), or -1. */
  quiz: number;
  public: boolean;
  hours: number;
  emojis: string[];
}

const NO: PollCan = { vote: false, change: false, retract: false, close: false, voters: false };

/** The poll as a message carries it when received, drawn while its state loads. */
export function firstLook(content: any, mine: boolean): PollState | null {
  const start = content?.["org.matrix.msc3381.poll.start"];
  if (!start) return null;
  const text = (o: any): string => o?.["org.matrix.msc1767.text"] || o?.["org.matrix.msc1767.message"]?.[0]?.body || o?.body || "";
  return {
    question: text(start.question),
    answers: (start.answers ?? []).map((a: any) => ({ id: String(a.id ?? ""), text: text(a), count: 0, mine: false, voters: [] })),
    multiple: (start.max_selections ?? 1) > 1,
    closed: !!start.closed,
    quiz: false,
    total: 0,
    mine: [],
    voters_known: false,
    expires: null,
    network: "",
    mine_poll: mine,
    can: NO,
  };
}

/** `poll_state`'s answer, with every field there. */
export function parsePoll(v: any): PollState | null {
  if (!v || typeof v !== "object" || !Array.isArray(v.answers)) return null;
  return {
    question: String(v.question ?? ""),
    answers: v.answers.map((a: any) => ({
      id: String(a.id ?? ""),
      text: String(a.text ?? ""),
      emoji: a.emoji ?? null,
      count: Number(a.count) || 0,
      mine: !!a.mine,
      correct: typeof a.correct === "boolean" ? a.correct : null,
      voters: Array.isArray(a.voters) ? a.voters.map((x: any) => ({ id: String(x.id ?? ""), name: String(x.name ?? ""), me: !!x.me })) : [],
    })),
    multiple: !!v.multiple,
    closed: !!v.closed,
    quiz: !!v.quiz,
    total: Number(v.total) || 0,
    mine: Array.isArray(v.mine) ? v.mine.map(String) : [],
    voters_known: !!v.voters_known,
    expires: typeof v.expires === "number" ? v.expires : null,
    network: String(v.network ?? ""),
    mine_poll: !!v.mine_poll,
    can: { ...NO, ...(v.can ?? {}) },
  };
}

/** The answers to send for a click on `answer`: a single-choice poll takes it (or takes the
 *  vote back when it was the one chosen), a multiple-choice poll adds or removes it. Null when
 *  the click may do nothing here (a vote that can't be changed or taken back). */
export function tap(p: PollState, answer: string): string[] | null {
  if (!p.can.vote) return null;
  const had = p.mine.includes(answer);
  const next = p.multiple ? (had ? p.mine.filter((x) => x !== answer) : [...p.mine, answer]) : had ? [] : [answer];
  if (next.length === 0 && !p.can.retract) return null;
  if (p.mine.length > 0 && next.length > 0 && !p.can.change) return null;
  return next;
}

/** The poll as it will be once `next` is the user's vote: shown at once, before the network
 *  answers (put back as it was if the vote fails). */
export function withMine(p: PollState, next: string[]): PollState {
  const before = new Set(p.mine);
  const after = new Set(next);
  const answers = p.answers.map((a) => {
    const delta = (after.has(a.id) ? 1 : 0) - (before.has(a.id) ? 1 : 0);
    if (delta === 0) return a;
    const others = a.voters.filter((v) => !v.me);
    return { ...a, count: Math.max(0, a.count + delta), mine: after.has(a.id), voters: delta > 0 ? [...others, { id: "me", name: "", me: true }] : others };
  });
  const total = p.total + (after.size ? 1 : 0) - (before.size ? 1 : 0);
  return { ...p, answers, mine: next, total: Math.max(0, total) };
}

/** A text's length as the network counts it (Messenger counts UTF-16 units). */
export function textLength(s: string, network: string): number {
  return network === "messenger" ? s.length : [...s].length;
}

/** What stops a new poll from being sent, in English (for `t`); null when it can go. */
export function problem(p: NewPoll, limits: PollLimits, network: string): string | null {
  const len = (s: string) => textLength(s, network);
  const answers = p.answers.map((a) => a.trim());
  if (!p.question.trim()) return "The poll needs a question.";
  if (len(p.question.trim()) > (limits.max_question ?? 255)) return "The question is too long.";
  if (answers.length < 2) return "A poll needs at least two answers.";
  if (answers.length > (limits.max_options ?? 12)) return "Too many answers.";
  if (answers.some((a) => !a)) return "An answer is empty.";
  if (answers.some((a) => len(a) > (limits.max_option ?? 100))) return "An answer is too long.";
  if (new Set(answers.map((a) => a.toLowerCase())).size !== answers.length) return "Two answers are the same.";
  if (p.quiz >= 0 && p.quiz >= answers.length) return "Pick the right answer.";
  return null;
}

/** A Discord duration ("1 week", "3 days", "8 hours"): the English text and its number. */
export function durationText(h: number): [string, number?] {
  if (h % 168 === 0) return h === 168 ? ["1 week"] : ["%1 weeks", h / 168];
  if (h % 24 === 0) return h === 24 ? ["1 day"] : ["%1 days", h / 24];
  return h === 1 ? ["1 hour"] : ["%1 hours", h];
}
