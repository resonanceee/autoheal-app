<script lang="ts">
  // macOS, file recovery: the service runs as root, but macOS still hides the user's files from it without Full Disk
  // Access. The popup (Guide.svelte) plays the steps (fdascene.ts): "Open Full Disk Access" opens that list and a Finder
  // window with the service's binary, which the user drags into the list. `check` asks again every second (one at a
  // time); Recover closes the popup and runs the search once access is there. "Not now" or Esc: `onlater`.
  import { onMount } from "svelte";
  import * as api from "./api";
  import { oldPrefs, POLL_MS } from "./a11yguide";
  import { fdaScene } from "./fdascene";
  import { t } from "./strings.svelte";
  import Guide from "./Guide.svelte";

  let { check, onlater }: { check: () => Promise<unknown>; onlater: () => void } = $props();
  /** undefined until known (the drawing waits for it); null: unknown, drawn as System Settings. */
  let major = $state<number | null>();
  api.a11yStatus().then((s) => (major = s.macos_major), () => (major = null));
  const old = $derived(oldPrefs(major ?? null));
  const mac = $derived(major === 12 ? { ...t.a11y.mac, securityPrivacy: t.a11y.mac.securityPrivacy12 } : t.a11y.mac);
  const pic = $derived(fdaScene(old, mac));

  onMount(() => {
    let busy = false;
    const poll = setInterval(() => {
      if (busy) return;
      busy = true;
      check().finally(() => (busy = false));
    }, POLL_MS);
    return () => clearInterval(poll);
  });

  function open() {
    api.openFullDiskAccess().catch(console.error);
    api.revealFile("/Library/PrivilegedHelperTools/autoheal").catch(console.error);
  }
</script>

{#if major !== undefined}
  <Guide id="fda" title={t.recover.fdaTitle} why={t.recover.fdaWhy} steps={old ? t.recover.fdaOldSteps : t.recover.fdaSteps} {pic} onescape={onlater}>
    {#snippet actions()}
      <button class="btn quiet" onclick={onlater}>{t.a11y.notNow}</button>
      <span class="grow"></span>
      <button class="btn primary" onclick={open}>{t.recover.fdaOpen}</button>
    {/snippet}
  </Guide>
{/if}
