<script lang="ts">
  // macOS: before a `confirm_ui` yes goes out, Autoheal needs the Accessibility permission. The popup (Guide.svelte)
  // shows the steps and a drawing that plays them (a11yscene.ts). It asks a11y_status every second and closes by itself
  // once the permission is there (the yes goes out); "Not now" or Esc sends a no. "I did it" with no permission a few
  // seconds later offers a restart. The logic is a11yguide.ts.
  import { onMount } from "svelte";
  import * as api from "./api";
  import { t } from "./strings.svelte";
  import { copyNotes, final, initial, oldPrefs, POLL_MS, step, type A11yStatus, type GuideEvent } from "./a11yguide";
  import { scene } from "./a11yscene";
  import Guide from "./Guide.svelte";

  /** `status`: the a11y_status that opened it (needed, not trusted). `ondone(true)`: the permission is there. */
  let { status, ondone }: { status: A11yStatus; ondone: (granted: boolean) => void } = $props();
  let g = $state(initial);
  /** The latest poll: other Autoheal copies come and go (a disk image ejected). */
  let now = $state<A11yStatus | null>(null);
  const notes = $derived(copyNotes(now ?? status, t.a11y));
  const old = $derived(oldPrefs(status.macos_major));
  const mac = $derived(status.macos_major === 12 ? { ...t.a11y.mac, securityPrivacy: t.a11y.mac.securityPrivacy12 } : t.a11y.mac);
  const pic = $derived(scene(old, mac));

  function send(e: GuideEvent) {
    if (final(g)) return;
    if (e.type === "status") now = e.status;
    g = step(g, e);
    if (final(g)) ondone(g.state === "granted");
  }

  onMount(() => {
    send({ type: "status", status });
    const poll = setInterval(() => api.a11yStatus().then((s) => send({ type: "status", status: s }), () => {}), POLL_MS);
    return () => clearInterval(poll);
  });
</script>

<Guide
  id="a11y"
  title={t.a11y.title}
  why={t.a11y.why}
  steps={old ? t.a11y.oldSteps : t.a11y.steps}
  {pic}
  status={[...notes, g.state === "waiting_after_done" ? t.a11y.checking : g.state === "restart_offer" ? `${t.a11y.readd} ${t.a11y.restartWhy}` : ""].filter(Boolean).join(" ")}
  focus={g.state === "restart_offer"}
  onescape={() => send({ type: "not_now" })}
>
  {#snippet actions()}
    <button class="btn quiet" onclick={() => send({ type: "not_now" })}>{t.a11y.notNow}</button>
    <span class="grow"></span>
    {#if g.state === "restart_offer"}
      <button class="btn primary" onclick={() => api.relaunch()}>{t.a11y.restart}</button>
    {:else}
      <button class="btn" onclick={() => send({ type: "did_it" })}>{t.a11y.didIt}</button>
      <button class="btn primary" onclick={() => api.a11yOpenPrivacy()}>{t.a11y.open}</button>
    {/if}
  {/snippet}
</Guide>
