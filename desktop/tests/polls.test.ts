// npm test (Node ≥ 23 runs TypeScript as it is).
import { test } from "node:test";
import assert from "node:assert/strict";
import { durationText, firstLook, parsePoll, problem, tap, withMine, type NewPoll, type PollState } from "../src/lib/util/polls.ts";

const can = { vote: true, change: true, retract: true, close: false, voters: true };
function poll(over: Partial<PollState> = {}): PollState {
  return {
    question: "Ce soir ?",
    answers: [
      { id: "a", text: "Ciné", count: 2, mine: true, voters: [{ id: "x", name: "Léa", me: false }, { id: "me", name: "", me: true }] },
      { id: "b", text: "Resto", count: 1, mine: false, voters: [] },
    ],
    multiple: false,
    closed: false,
    quiz: false,
    total: 3,
    mine: ["a"],
    voters_known: true,
    expires: null,
    network: "whatsapp",
    mine_poll: false,
    can,
    ...over,
  };
}

test("a click on a single-choice poll takes the answer, or takes the vote back", () => {
  assert.deepEqual(tap(poll(), "b"), ["b"]);
  assert.deepEqual(tap(poll(), "a"), []);
  assert.equal(tap(poll({ can: { ...can, retract: false } }), "a"), null);
  assert.equal(tap(poll({ can: { ...can, change: false } }), "b"), null);
  assert.equal(tap(poll({ can: { ...can, vote: false } }), "b"), null);
});

test("a click on a multiple-choice poll adds or removes the answer", () => {
  assert.deepEqual(tap(poll({ multiple: true }), "b"), ["a", "b"]);
  assert.deepEqual(tap(poll({ multiple: true }), "a"), []);
});

test("the vote shows at once", () => {
  const p = withMine(poll(), ["b"]);
  assert.deepEqual(
    p.answers.map((a) => [a.id, a.count, a.mine, a.voters.some((v) => v.me)]),
    [
      ["a", 1, false, false],
      ["b", 2, true, true],
    ],
  );
  assert.equal(p.total, 3);
  assert.equal(withMine(poll(), []).total, 2);
});

test("the engine's poll and the message's own are read", () => {
  const p = parsePoll({ question: "Q", answers: [{ id: "1", text: "Oui", count: 2, correct: true, emoji: { name: "👍" } }], expires: 5, can: { vote: true } });
  assert.equal(p?.answers[0].correct, true);
  assert.equal(p?.expires, 5);
  assert.equal(p?.can.close, false);
  assert.equal(parsePoll(""), null);
  const first = firstLook({ "org.matrix.msc3381.poll.start": { question: { body: "Q?" }, answers: [{ id: "1", "org.matrix.msc1767.text": "A" }], max_selections: 2 } }, true);
  assert.equal(first?.question, "Q?");
  assert.equal(first?.answers[0].text, "A");
  assert.equal(first?.multiple, true);
  assert.equal(first?.can.vote, false);
});

test("a new poll is checked against the network's limits", () => {
  const spec = (over: Partial<NewPoll> = {}): NewPoll => ({ question: "Q", answers: ["a", "b"], multiple: false, quiz: -1, public: false, hours: 0, emojis: [], ...over });
  const limits = { max_options: 3, max_question: 5, max_option: 4 };
  assert.equal(problem(spec(), limits, "telegram"), null);
  assert.equal(problem(spec({ question: " " }), limits, "telegram"), "The poll needs a question.");
  assert.equal(problem(spec({ question: "too long" }), limits, "telegram"), "The question is too long.");
  assert.equal(problem(spec({ answers: ["a"] }), limits, "telegram"), "A poll needs at least two answers.");
  assert.equal(problem(spec({ answers: ["a", "b", "c", "d"] }), limits, "telegram"), "Too many answers.");
  assert.equal(problem(spec({ answers: ["a", "abcde"] }), limits, "telegram"), "An answer is too long.");
  assert.equal(problem(spec({ answers: ["Oui", "oui"] }), limits, "telegram"), "Two answers are the same.");
  assert.equal(problem(spec({ quiz: 2 }), limits, "telegram"), "Pick the right answer.");
  // Messenger counts UTF-16 units: an emoji is two.
  assert.equal(problem(spec({ answers: ["a", "🙂🙂🙂"] }), limits, "telegram"), null);
  assert.equal(problem(spec({ answers: ["a", "🙂🙂🙂"] }), limits, "messenger"), "An answer is too long.");
});

test("durations read as people say them", () => {
  assert.deepEqual(durationText(1), ["1 hour"]);
  assert.deepEqual(durationText(8), ["%1 hours", 8]);
  assert.deepEqual(durationText(72), ["%1 days", 3]);
  assert.deepEqual(durationText(336), ["%1 weeks", 2]);
});
