/** The questions asked before, as a shell has them: `at` is the one shown, or none while a new one is written. */
export type Recall = { asked: string[]; at: number | null; draft: string };

export const NOTHING_ASKED: Recall = { asked: [], at: null, draft: "" };

export const remember = ({ asked }: Recall, question: string): Recall => ({
  ...NOTHING_ASKED,
  asked: asked.at(-1) === question ? asked : [...asked, question],
});

/**
 * What Up or Down puts in the field, or null if the key only moves the caret:
 * in a question being written, unless the caret is at its start already.
 */
export function recalled(recall: Recall, key: string, text: string, caret: number): [Recall, string] | null {
  const { asked, at, draft } = recall;
  const free = at === null ? !text || !caret : text === asked[at];
  if (!free || (key !== "ArrowUp" && key !== "ArrowDown")) return null;
  const to = (at ?? asked.length) + (key === "ArrowUp" ? -1 : 1);
  if (to < 0 || to > asked.length) return null;
  if (to === asked.length) return [{ asked, at: null, draft: "" }, draft];
  return [{ asked, at: to, draft: at === null ? text : draft }, asked[to] ?? ""];
}
