/** A question in the chat box, and how its answer comes about. */

interface Said {
  answer: string;
  /** The ids of what fits the question. */
  items: string[];
  open_item_kept_out: boolean;
}

/** What the server says while it works, one after the other. */
export type Step =
  | { step: "searching"; words: string; from: string | null; to: string | null }
  | { step: "describing"; items: number }
  | { step: "reading"; items: number }
  | { step: "starting" }
  | { step: "looking_for"; words: string }
  | { step: "words"; text: string }
  | ({ step: "done" } & Said)
  | { step: "failed"; message: string };

export interface Turn {
  id: number;
  question: string;
  /** The steps that are done, in words. */
  past: string[];
  /** The step that runs, and since when. */
  doing: string;
  since: number;
  began: number;
  /** How long it all took, in milliseconds. */
  took?: number;
  /** The model's program has to start or to connect first. */
  starting?: boolean;
  /** How many items the model got. */
  items: number;
  /** What was searched for, as the question was read, and then as the model wanted it. */
  sought: string;
  again?: boolean;
  /** Images that get a description first. */
  describing?: number;
  /** The answer as far as it is written. */
  words: string;
  said?: Said;
  problem?: string;
}

const SEARCHING = "Searching your library…";

export function asked(id: number, question: string): Turn {
  const now = Date.now();
  return { id, question, past: [], doing: SEARCHING, since: now, began: now, items: 0, sought: "", words: "" };
}

const count = (items: number) => `${items} ${items === 1 ? "item" : "items"}`;

/** Ends the step that runs, and begins the next. */
const go = (turn: Turn, past: string, doing: string): Turn => ({
  ...turn,
  past: [...turn.past, past],
  doing,
  since: Date.now(),
});

/** What the model has done once it goes on to something else. */
const read = ({ items }: Turn, name: string) =>
  items ? `${name} read ${count(items)}` : `${name} thought about the question`;

/** The model has the question and the items before it. */
function toModel(turn: Turn, items: number, name: string): Turn {
  const { again } = turn;
  const doing = items
    ? `${name} is reading ${count(items)}…`
    : again
      ? `${name} is answering…`
      : `${name} is working out what to search for…`;
  if (turn.starting) return { ...go(turn, `Connected to ${name}`, doing), starting: false };
  if (turn.describing) {
    const past = `${name} described ${images(turn.describing)}, for this and later questions`;
    return { ...go(turn, past, doing), describing: 0, items };
  }
  return { ...go(turn, searched(turn, items), doing), items };
}

const images = (n: number) => `${n} new ${n === 1 ? "image" : "images"}`;

const searched = ({ again, sought }: Turn, items?: number) =>
  `Searched ${again ? "again" : "your library"}${sought && ` for ${sought}`}${items === undefined ? "" : `: ${count(items)} to read`}`;

/** The words and days a question was read as. */
const soughtIn = ({ words, from, to }: { words: string; from: string | null; to: string | null }) =>
  [words && `“${words}”`, from && (from === to ? from : `${from} to ${to ?? "now"}`)].filter(Boolean).join(", ");

/** The turn once the server has said this. */
export function after(turn: Turn, step: Step, name: string): Turn {
  switch (step.step) {
    case "searching":
      return { ...turn, doing: SEARCHING, sought: soughtIn(step) };
    case "describing":
      return { ...go(turn, searched(turn), `${name} is looking at ${images(step.items)}…`), describing: step.items };
    case "reading":
      return toModel(turn, step.items, name);
    case "starting":
      return { ...turn, starting: true, doing: `Connecting to ${name}…`, since: Date.now() };
    case "looking_for":
      return { ...go(turn, `${read(turn, name)} and wants another search`, "Searching again…"), sought: step.words && `“${step.words}”`, again: true };
    case "words": {
      const writing = turn.words ? turn : go(turn, read(turn, name), `${name} is writing…`);
      return { ...writing, words: turn.words + step.text };
    }
    case "done": {
      const past = turn.words ? turn.past : [...turn.past, read(turn, name)];
      return { ...turn, past, said: step, took: Date.now() - turn.began };
    }
    case "failed":
      return { ...turn, problem: step.message };
  }
}

/** Still being answered. */
export const isOpen = (t: Turn) => !t.said && !t.problem;
