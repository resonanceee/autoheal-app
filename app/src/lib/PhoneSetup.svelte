<script lang="ts">
  // Android: the two switches only the user can turn on, "Do it for me" (Autoheal's accessibility helper) and usage
  // access, with the steps for Android 13+'s "restricted settings" when this install needs them. The helper's
  // disclosure is shown before its setting opens (Play's AccessibilityService policy asks for it; right for testers too).
  // State is read again whenever the app comes back from Android's Settings.
  import { invoke } from "@tauri-apps/api/core";
  import { onMount } from "svelte";
  import { t } from "./strings.svelte";

  type Setup = { helper: boolean; usage: boolean; restricted: boolean };
  let { onstate }: { onstate?: (s: Setup) => void } = $props();
  let s = $state<Setup | null>(null);
  let open = $state<"helper" | "usage" | null>(null);

  const load = () =>
    invoke<Setup>("phone_setup").then((v) => {
      s = v;
      onstate?.(v);
    }, () => {});
  const go = (target: string) => invoke("phone_open", { target }).catch(() => {});

  onMount(() => {
    load();
    const back = () => document.visibilityState === "visible" && load();
    document.addEventListener("visibilitychange", back);
    return () => document.removeEventListener("visibilitychange", back);
  });
</script>

{#if s}
  <h2 class="label">{t.phone.title}</h2>
  <div class="group phone">
    {#each [["helper", s.helper], ["usage", s.usage]] as const as [k, on]}
      <div class="row">
        <span>{k === "helper" ? t.phone.helper : t.phone.usage}</span>
        <b class:on>{on ? t.phone.on : t.phone.off}</b>
        {#if !on}<button class="btn" aria-expanded={open === k} onclick={() => (open = open === k ? null : k)}>{t.phone.setUp}</button>{/if}
      </div>
      {#if open === k && !on}
        <div class="steps">
          <p>{k === "helper" ? t.phone.disclosure : t.phone.usageLead}</p>
          {#if s.restricted}
            <p>{t.phone.restricted}</p>
            <button class="btn" onclick={() => go("app_info")}>{t.phone.openAppInfo}</button>
          {/if}
          <p>{k === "helper" ? t.phone.helperStep : t.phone.usageStep}</p>
          <button class="btn primary" onclick={() => go(k === "helper" ? "accessibility" : "usage_access")}>{k === "helper" ? t.phone.agree : t.phone.openUsage}</button>
        </div>
      {/if}
    {/each}
  </div>
{/if}

<style>
  .phone { display: grid; margin-bottom: 8px; }
  /* Wraps at phone width and large text: the button goes under its label instead of off the screen. */
  .row { display: flex; flex-wrap: wrap; align-items: center; gap: 8px 12px; padding: 10px 16px; min-height: 56px; }
  .row .btn { margin-left: auto; min-height: 44px; }
  .row + .row, .steps + .row { border-top: 1px solid var(--hair); }
  .row span { flex: 1 1 8em; }
  .row b { font-weight: 600; color: var(--w-sub); }
  .row b.on { color: var(--ok); }
  .steps { display: grid; gap: 10px; justify-items: start; padding: 0 16px 16px; }
  .steps p { margin: 0; color: var(--w-sub); }
</style>
