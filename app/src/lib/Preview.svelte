<script lang="ts">
  // A find before it is restored (the service's recover_preview, which only reads the deleted copy): a folder's first
  // items, an image, a text's first lines, a PDF where the web view shows one (WebView2). Nothing else: the row's
  // name, place, date and size are the preview.
  import { onDestroy } from "svelte";
  import * as api from "./api";
  import Icon from "./Icon.svelte";
  import { t } from "./strings.svelte";

  let { f }: { f: api.Found } = $props();
  let p = $state<api.RecoverPreview | null>(null);
  let pdf = $state("");
  // svelte-ignore state_referenced_locally
  api.recoverPreview(f.id).then(
    (r) => {
      p = r;
      if (r.kind === "pdf") pdf = URL.createObjectURL(new Blob([Uint8Array.from(atob(r.data), (c) => c.charCodeAt(0))], { type: "application/pdf" }));
    },
    () => (p = { kind: "none" }),
  );
  onDestroy(() => pdf && URL.revokeObjectURL(pdf));
</script>

{#if !p}
  <span class="pv wait" aria-hidden="true"></span>
{:else if p.kind === "image"}
  <img class="pv" src="data:{p.mime};base64,{p.data}" alt={f.name} />
{:else if p.kind === "text"}
  <pre class="pv text" aria-label={f.name}>{p.text}</pre>
{:else if p.kind === "pdf" && pdf}
  <iframe class="pv pdf" src="{pdf}#toolbar=0&navpanes=0&view=FitH" title={f.name}></iframe>
{:else if p.kind === "folder"}
  <ul class="pv items" aria-label={t.recover.held(f.name)}>
    {#each p.items as it}<li><Icon name={it.folder ? "folder" : "file"} /><span>{it.name}</span></li>{/each}
    {#if p.more}<li class="more">{t.recover.more(p.more)}</li>{/if}
    {#if !p.items.length}<li class="more">{t.recover.emptyFolder}</li>{/if}
  </ul>
{/if}

<style>
  .pv { display: block; margin-top: 8px; border-radius: 10px; border: 1px solid var(--hair); background: var(--pane); max-width: 100%; }
  .wait { height: 48px; width: 160px; opacity: 0.6; }
  img.pv { max-height: 180px; width: auto; object-fit: contain; }
  .text { margin-top: 8px; padding: 8px 10px; max-height: 160px; overflow: hidden; white-space: pre-wrap; overflow-wrap: anywhere; font: 13px/1.45 ui-monospace, "Cascadia Mono", Consolas, monospace; color: var(--w-sub); }
  .pdf { width: 100%; height: 220px; }
  .items { list-style: none; padding: 6px 10px; display: grid; gap: 2px; font-size: 14px; }
  .items li { display: flex; align-items: center; gap: 8px; min-width: 0; }
  .items li span { overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
  .items :global(.ic) { width: 15px; height: 15px; flex: none; color: var(--acc); }
  .more { color: var(--w-sub); }
</style>
