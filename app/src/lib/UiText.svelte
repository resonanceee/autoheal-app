<script lang="ts" module>
  // `{ui:NAME}` right before a word in a step ("Click {ui:control_center} Control Center"): the token and its one space.
  const TOKEN = /\{ui:([a-z_]+)\} ?/g;
  /** The text as plain words (PDF, saved .json): tokens dropped, the word stays. */
  export const plain = (s: string) => s.replace(TOKEN, "");
  /** Plain runs, and each token with the word after it (kept on one line with its icon). */
  function parts(s: string): { ui?: string; text: string }[] {
    const split = s.split(TOKEN); // odd entries are the names
    const out: { ui?: string; text: string }[] = [{ text: split[0] }];
    for (let i = 1; i < split.length; i += 2) {
      const [, word, rest] = /^(\S*)(.*)$/s.exec(split[i + 1])!;
      out.push({ ui: split[i], text: word }, { text: rest });
    }
    return out;
  }
</script>

<script lang="ts">
  // A step text with a small icon next to each element to click, never instead of its word: the icon is aria-hidden,
  // the word carries the meaning. Unknown names show the word alone. Colour follows the text.
  import { uiIcons } from "./icons";
  let { text }: { text: string } = $props();
</script>

{#each parts(text) as p}{#if p.ui && uiIcons[p.ui]}<span class="nobr"><svg class="ic ui" viewBox="0 0 24 24" aria-hidden="true"><path d={uiIcons[p.ui]} /></svg>{p.text}</span>{:else}{p.text}{/if}{/each}

<style>
  .nobr { white-space: nowrap; }
  .ui { width: 1.1em; height: 1.1em; vertical-align: -0.2em; margin-right: 0.25em; stroke-width: 2; }
</style>
