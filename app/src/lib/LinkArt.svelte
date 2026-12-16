<script lang="ts">
  // The picture on the "Check with your computer" sheet (LinkCheck.svelte): the phone, a USB-C cable and the computer,
  // drawn inline (vector at any scale) and animated by phase. Before the computer answers (pending, opened) the plugs
  // slide in and light travels phone to computer; phone seen / checking: light both ways, a sweep on the laptop
  // screen, the brand's three dots on the phone; done: a check on the tile. Failed or expired: plugged in, quiet;
  // `loose` (no computer answered): unplugged, still. Transforms, opacity and dash offsets only. Decorative.
  let { phase, ios, loose }: { phase: string; ios: boolean; loose: boolean } = $props();
  const id = "la" + Math.random().toString(36).slice(2, 8); // gradient ids: one set per instance
  const wait = $derived(!loose && (phase === "pending" || phase === "opened"));
  const on = $derived(!loose && ["opened", "phone_seen", "checking", "done"].includes(phase));
  const busy = $derived(!loose && (phase === "phone_seen" || phase === "checking"));
  const done = $derived(!loose && phase === "done");
  const off = $derived(!loose && (phase === "failed" || phase === "expired"));
  // The cable, phone plug to laptop plug; L is its length (pulses travel it with a dash offset).
  const CABLE = "M55 114 C55 132, 80 136, 95 124 S 110 105.5, 124 105.5";
</script>

{#snippet ah(x: number, y: number, w: number)}
  <!-- The "ah." mark (Logo.svelte's strokes), w px wide, top-left at x,y. -->
  <g transform="translate({x} {y}) scale({w / 71}) translate(0 -8)">
    <g fill="none" stroke="#14161a" stroke-width="7.4" stroke-linecap="round" stroke-linejoin="round">
      <circle cx="14.5" cy="39.4" r="9.6" /><path d="M24.1 29.8V49" /><path d="M35 13V49M35 40c0-6.4 4.3-10.2 9.4-10.2S53.8 33.4 53.8 40V49" />
    </g>
    <circle cx="64.5" cy="46" r="4.9" fill="#0b6bcb" />
  </g>
{/snippet}

<svg class="art" class:ios class:wait class:on class:busy class:done class:off class:loose viewBox="0 0 320 128" aria-hidden="true">
  <defs>
    <linearGradient id="{id}-metal" x1="0" y1="0" x2="0" y2="1"><stop class="m-hi" offset="0" /><stop class="m-lo" offset="1" /></linearGradient>
    <linearGradient id="{id}-base" x1="0" y1="0" x2="0" y2="1"><stop class="b-hi" offset="0" /><stop class="b-lo" offset="1" /></linearGradient>
    <linearGradient id="{id}-shell" x1="0" y1="0" x2="1" y2="0"><stop offset="0" stop-color="#9aa0aa" /><stop offset="0.5" stop-color="#e4e7ec" /><stop offset="1" stop-color="#8b919b" /></linearGradient>
    <linearGradient id="{id}-shellv" x1="0" y1="0" x2="0" y2="1"><stop offset="0" stop-color="#9aa0aa" /><stop offset="0.5" stop-color="#e4e7ec" /><stop offset="1" stop-color="#8b919b" /></linearGradient>
    <linearGradient id="{id}-glass" x1="0" y1="0" x2="1" y2="1"><stop offset="0" stop-color="#fff" stop-opacity="0.1" /><stop offset="0.45" stop-color="#fff" stop-opacity="0.02" /><stop offset="0.46" stop-color="#fff" stop-opacity="0" /></linearGradient>
    <linearGradient id="{id}-wall" x1="0" y1="0" x2="1" y2="1"><stop class="w-hi" offset="0" /><stop class="w-lo" offset="1" /></linearGradient>
    <linearGradient id="{id}-tile" x1="0" y1="0" x2="0" y2="1"><stop offset="0" stop-color="#fed13a" /><stop offset="1" stop-color="#f6ba06" /></linearGradient>
    <linearGradient id="{id}-sweep" x1="0" y1="0" x2="1" y2="0"><stop offset="0" stop-color="#fff" stop-opacity="0" /><stop offset="0.5" stop-color="#fff" stop-opacity="0.5" /><stop offset="1" stop-color="#fff" stop-opacity="0" /></linearGradient>
    <radialGradient id="{id}-glow"><stop offset="0" class="g-in" /><stop offset="1" class="g-out" /></radialGradient>
    <radialGradient id="{id}-shadow"><stop offset="0" stop-color="#000" stop-opacity="0.22" /><stop offset="1" stop-color="#000" stop-opacity="0" /></radialGradient>
    <clipPath id="{id}-screen"><rect x="149" y="13" width="140" height="85" rx="2.5" /></clipPath>
    <clipPath id="{id}-track"><rect x="191" y="73" width="56" height="3.4" rx="1.7" /></clipPath>
  </defs>

  <!-- Soft contact shadows -->
  <ellipse cx="219" cy="110" rx="96" ry="5" fill="url(#{id}-shadow)" />
  <ellipse cx="55" cy="106" rx="30" ry="4" fill="url(#{id}-shadow)" />

  <!-- Cable, its pulses, then the plugs (their metal tips go under the devices) -->
  <g class="lead">
    <path class="cable-edge" d={CABLE} />
    <path class="cable" d={CABLE} />
    <g class="pulses">
      <path class="pulse halo fwd a" d={CABLE} /><path class="pulse core fwd a" d={CABLE} /><path class="pulse spark fwd a" d={CABLE} />
      <path class="pulse halo fwd b" d={CABLE} /><path class="pulse core fwd b" d={CABLE} /><path class="pulse spark fwd b" d={CABLE} />
      <path class="pulse halo back" d={CABLE} /><path class="pulse core back" d={CABLE} /><path class="pulse spark back" d={CABLE} />
    </g>
    <g class="plug p-phone">
      <rect x="51.6" y="96" width="6.8" height="8" rx="1.6" fill="url(#{id}-shell)" />
      <rect x="53.4" y="98" width="3.2" height="5" rx="0.8" fill="#4a4f58" opacity="0.55" />
      <rect class="boot" x="49.4" y="104.6" width="11.2" height="14" rx="3.2" />
      <rect class="boot-hi" x="51" y="106.2" width="1.5" height="10.8" rx="0.75" />
    </g>
    <g class="plug p-mac">
      <rect x="131" y="102.1" width="8" height="6.8" rx="1.6" fill="url(#{id}-shellv)" />
      <rect x="132" y="103.9" width="5" height="3.2" rx="0.8" fill="#4a4f58" opacity="0.55" />
      <rect class="boot" x="117.2" y="99.9" width="14.2" height="11.2" rx="3.2" />
      <rect class="boot-hi" x="118.8" y="101.5" width="11" height="1.5" rx="0.75" />
    </g>
  </g>

  <!-- The laptop: Mac (aluminium, notch) or a generic one (charcoal, webcam) -->
  <g class="laptop">
    {#if ios}
      <path class="lid" d="M144 104V15a7 7 0 0 1 7-7h136a7 7 0 0 1 7 7v89z" fill="url(#{id}-metal)" />
      <rect x="146.6" y="10.6" width="144.8" height="90" rx="5" fill="#0c0d0f" />
    {:else}
      <path class="lid" d="M144 104V12a4 4 0 0 1 4-4h142a4 4 0 0 1 4 4v92z" fill="url(#{id}-metal)" />
      <rect x="146.5" y="10.5" width="145" height="91" rx="2.5" fill="#0c0d0f" />
    {/if}
    <g clip-path="url(#{id}-screen)">
      <rect x="149" y="13" width="140" height="85" class="dark-screen" />
      <g class="screen-on">
        <rect x="149" y="13" width="140" height="85" fill="url(#{id}-wall)" />
        <rect class="sweep" x="149" y="13" width="34" height="85" fill="url(#{id}-sweep)" />
        <g class="tile-wrap">
          <g class="tile">
            <rect x="204" y="40" width="30" height="30" rx="7.4" fill="url(#{id}-tile)" />
            <rect x="204.5" y="40.5" width="29" height="29" rx="6.9" fill="none" stroke="#fff" stroke-opacity="0.45" />
            {@render ah(209.3, 48.5, 19.4)}
          </g>
        </g>
        <g class="bar">
          <rect x="191" y="73" width="56" height="3.4" rx="1.7" class="track" />
          <g clip-path="url(#{id}-track)"><rect class="shimmer" x="191" y="73" width="20" height="3.4" rx="1.7" /></g>
        </g>
        <g class="badge">
          <circle cx="234" cy="40" r="7.6" class="ok" />
          <path class="tick" d="M230.4 40.2l2.5 2.5 4.8-5" />
        </g>
      </g>
    </g>
    <rect x="149" y="13" width="140" height="85" rx="2.5" fill="url(#{id}-glass)" pointer-events="none" />
    {#if ios}
      <path d="M212 13h14v2.4a1.8 1.8 0 0 1-1.8 1.8h-10.4a1.8 1.8 0 0 1-1.8-1.8z" fill="#0c0d0f" />
      <circle cx="219" cy="14.8" r="0.8" fill="#24314a" />
    {:else}
      <circle cx="219" cy="11.8" r="0.9" fill="#2a3346" />
    {/if}
    <path class="base" d="M132 104h174v2.6a3.6 3.6 0 0 1-3.6 3.6h-166.8a3.6 3.6 0 0 1-3.6-3.6z" fill="url(#{id}-base)" />
    <path class="base-edge" d="M132 104.5h174" />
    {#if ios}<rect x="207" y="104" width="24" height="1.8" rx="0.9" class="scoop" />{:else}<rect x="132" y="104" width="174" height="0.9" class="hinge" />{/if}
  </g>

  <!-- The phone: iPhone (Dynamic Island) or Android (punch-hole camera) -->
  <g class="phone">
    {#if ios}
      <rect x="28.8" y="22" width="1.6" height="6" rx="0.8" class="key" />
      <rect x="28.8" y="32" width="1.6" height="10" rx="0.8" class="key" />
      <rect x="28.8" y="45" width="1.6" height="10" rx="0.8" class="key" />
      <rect x="79.6" y="34" width="1.6" height="15" rx="0.8" class="key" />
      <rect x="30" y="6" width="50" height="98" rx="11" fill="url(#{id}-metal)" class="frame" />
      <rect x="31.8" y="7.8" width="46.4" height="94.4" rx="9.4" fill="#0c0d0f" />
      <rect x="33.2" y="9.2" width="43.6" height="91.6" rx="8.2" class="pscreen" />
    {:else}
      <rect x="79.6" y="24" width="1.6" height="14" rx="0.8" class="key" />
      <rect x="79.6" y="42" width="1.6" height="8" rx="0.8" class="key" />
      <rect x="30" y="6" width="50" height="98" rx="7.5" fill="url(#{id}-metal)" class="frame" />
      <rect x="31.4" y="7.4" width="47.2" height="95.2" rx="6.3" fill="#0c0d0f" />
      <rect x="32.6" y="8.6" width="44.8" height="92.8" rx="5.3" class="pscreen" />
    {/if}
    <g class="papp">
      <rect x="47" y="35" width="16" height="16" rx="4" fill="url(#{id}-tile)" />
      {@render ah(49.6, 39.4, 10.8)}
      <g class="dots">
        <circle cx="49" cy="62" r="1.9" /><circle cx="55" cy="62" r="1.9" /><circle cx="61" cy="62" r="1.9" />
      </g>
    </g>
    {#if ios}
      <rect x="48.5" y="12" width="13" height="4" rx="2" fill="#0c0d0f" />
      <rect x="47" y="96.6" width="16" height="1.3" rx="0.65" class="home" />
    {:else}
      <circle cx="55" cy="13.4" r="1.9" fill="#0c0d0f" />
    {/if}
    <rect x="33.2" y="9.2" width="43.6" height="91.6" rx="8.2" fill="url(#{id}-glass)" />
  </g>

  <!-- Light at the two ports -->
  <circle class="glow g-phone" cx="55" cy="104" r="9" fill="url(#{id}-glow)" />
  <circle class="glow g-mac" cx="132" cy="105.5" r="9" fill="url(#{id}-glow)" />
</svg>

<style>
  .art {
    /* Light: silver Apple metal / charcoal PC and Android; white cable for the iPhone, black for Android. */
    --m-hi: #3a3e46; --m-lo: #24272c; --m-edge: #17191c;
    --b-hi: #41454e; --b-lo: #1f2226;
    --cable: #2b2e34; --cable-edge: #131518; --boot-hi: rgba(255, 255, 255, 0.18);
    --pscreen: #f5f7fb; --dark-screen: #16181c;
    --w-hi: #e6eefa; --w-lo: #bcd0ef;
    width: 100%; max-width: 320px; height: auto; justify-self: center; overflow: visible;
  }
  .art.ios {
    --m-hi: #f1f3f6; --m-lo: #c5cad3; --m-edge: #9ba2ae;
    --b-hi: #e7eaef; --b-lo: #aab0bb;
    --cable: #fbfcfd; --cable-edge: #aeb4bf; --boot-hi: rgba(255, 255, 255, 0.9);
  }
  :global([data-theme="dark"]) .art {
    --m-hi: #4a4e57; --m-lo: #2e3137; --m-edge: #6b717c;
    --b-hi: #50545d; --b-lo: #2a2d32; --cable: #3d4149; --cable-edge: #80868f;
    --pscreen: #232429; --dark-screen: #101114;
    --w-hi: #22324c; --w-lo: #0f1828;
  }
  :global([data-theme="dark"]) .art.ios {
    --m-hi: #d2d6dd; --m-lo: #9ba1ac; --m-edge: #7b828e;
    --b-hi: #c6cbd3; --b-lo: #8d939e; --cable-edge: #8a909b;
  }
  .m-hi { stop-color: var(--m-hi); } .m-lo { stop-color: var(--m-lo); }
  .b-hi { stop-color: var(--b-hi); } .b-lo { stop-color: var(--b-lo); }
  .w-hi { stop-color: var(--w-hi); } .w-lo { stop-color: var(--w-lo); }
  .g-in { stop-color: var(--acc); stop-opacity: 0.55; } .g-out { stop-color: var(--acc); stop-opacity: 0; }
  .lid, .frame { stroke: var(--m-edge); stroke-width: 0.6; }
  .base { stroke: var(--m-edge); stroke-width: 0.6; }
  .base-edge { stroke: rgba(255, 255, 255, 0.5); stroke-width: 0.6; }
  .scoop { fill: var(--m-edge); opacity: 0.55; }
  .hinge { fill: #000; opacity: 0.35; }
  .key { fill: var(--m-edge); }
  .pscreen { fill: var(--pscreen); }
  .dark-screen { fill: var(--dark-screen); }
  .home { fill: var(--w-fg); opacity: 0.55; }
  .cable-edge, .cable, .pulse { fill: none; stroke-linecap: round; }
  .cable-edge { stroke: var(--cable-edge); stroke-width: 5; }
  .cable { stroke: var(--cable); stroke-width: 3.6; }
  .boot { fill: var(--cable); stroke: var(--cable-edge); stroke-width: 0.7; }
  .boot-hi { fill: var(--boot-hi); }
  .pulse { stroke: var(--acc); stroke-dasharray: 12 400; stroke-dashoffset: 12px; opacity: 0; }
  .halo { stroke-width: 8; stroke-opacity: 0.25; }
  .core { stroke-width: 3; }
  .spark { stroke: #fff; stroke-width: 1.2; stroke-opacity: 0.85; }
  .dots circle { fill: var(--acc); opacity: 0.35; }
  .glow { opacity: 0; }
  .track { fill: #fff; opacity: 0.55; }
  .shimmer { fill: var(--acc); }
  .ok { fill: var(--ok); stroke: #fff; stroke-width: 1.4; }
  .tick { fill: none; stroke: #fff; stroke-width: 2; stroke-linecap: round; stroke-linejoin: round; stroke-dasharray: 12; stroke-dashoffset: 0; }
  .tile, .badge, .p-phone, .p-mac, .papp { transform-box: fill-box; transform-origin: center; }
  .tile-wrap, .bar, .badge, .screen-on, .sweep { opacity: 0; }
  :global([data-theme="dark"]) .track { opacity: 0.18; }
  :global([data-theme="dark"]) .sweep { fill-opacity: 0.55; }

  /* Static frame per phase (also what reduced motion shows). */
  .loose .p-phone { transform: translateY(9px); }
  .loose .p-mac { transform: translateX(-9px); }
  .loose .papp { opacity: 0.5; }
  .wait .glow, .on .glow { opacity: 0.4; }
  .on .screen-on, .on .tile-wrap { opacity: 1; }
  .busy .tile-wrap, .done .tile-wrap { transform: translateY(-5px); }
  .busy .bar { opacity: 1; }
  .busy .dots circle, .done .dots circle { opacity: 1; }
  .done .badge { opacity: 1; transform: translateY(-5px); }
  .busy .shimmer { transform: translateX(18px); }
  .off .lead, .off .glow { opacity: 0.4; }
  .off .glow { opacity: 0; }
  .off .papp { opacity: 0.5; }

  @media (prefers-reduced-motion: no-preference) {
    .screen-on, .tile-wrap, .bar, .lead, .papp, .dots circle, .glow { transition: opacity 0.6s ease, transform 0.5s ease; }
    .on .tile { animation: pop 0.6s cubic-bezier(0.34, 1.56, 0.64, 1) 0.25s both; }
    .screen-on { transition-duration: 0.35s; }
    .done .badge { animation: badge 0.55s cubic-bezier(0.34, 1.7, 0.64, 1) 0.1s both; }
    .done .tick { animation: tick 0.35s ease-out 0.4s both; }

    /* Before the computer answers: the plugs slide in, the ports light, a pulse runs phone to computer; then again. */
    .wait .p-phone { animation: in-y 5s cubic-bezier(0.3, 0.7, 0.3, 1) infinite; }
    .wait .p-mac { animation: in-x 5s cubic-bezier(0.3, 0.7, 0.3, 1) 0.15s infinite; }
    .wait .glow { animation: port 5s ease-out infinite; }
    .wait .g-mac { animation-delay: 0.15s; }
    .wait .fwd { animation: once 5s cubic-bezier(0.45, 0, 0.55, 1) infinite; }
    .wait .fwd.b { animation-delay: 1.15s; }

    /* Connected and checking: light both ways, a sweep across the laptop screen, the three dots in turn. */
    .busy .fwd.a { animation: run 1.6s cubic-bezier(0.45, 0, 0.55, 1) infinite; }
    .busy .back { animation: run-back 1.6s cubic-bezier(0.45, 0, 0.55, 1) 0.8s infinite; }
    .busy .glow { animation: breathe 1.6s ease-in-out infinite; }
    .busy .sweep { animation: sweep 2.4s ease-in-out infinite; }
    .busy .shimmer { animation: shimmer 1.3s ease-in-out infinite alternate; }
    .busy .dots circle { animation: dot 1.2s ease-in-out infinite; }
    .busy .dots circle:nth-child(2) { animation-delay: 0.2s; }
    .busy .dots circle:nth-child(3) { animation-delay: 0.4s; }
  }
  @keyframes in-y { 0%, 10% { transform: translateY(9px); } 26%, 86% { transform: none; } 97%, 100% { transform: translateY(9px); } }
  @keyframes in-x { 0%, 10% { transform: translateX(-9px); } 26%, 86% { transform: none; } 97%, 100% { transform: translateX(-9px); } }
  @keyframes port { 0%, 24% { opacity: 0; } 30% { opacity: 1; } 44%, 84% { opacity: 0.4; } 92%, 100% { opacity: 0; } }
  @keyframes once {
    0%, 32% { stroke-dashoffset: 12px; opacity: 0; } 34% { opacity: 1; }
    56% { stroke-dashoffset: -87px; opacity: 1; } 57%, 100% { stroke-dashoffset: -87px; opacity: 0; }
  }
  @keyframes run { 0% { stroke-dashoffset: 12px; opacity: 0; } 8%, 90% { opacity: 1; } 100% { stroke-dashoffset: -87px; opacity: 0; } }
  @keyframes run-back { 0% { stroke-dashoffset: -87px; opacity: 0; } 8%, 90% { opacity: 1; } 100% { stroke-dashoffset: 12px; opacity: 0; } }
  @keyframes breathe { 50% { opacity: 0.85; } }
  @keyframes sweep { 0% { transform: translateX(-40px); opacity: 0; } 15%, 85% { opacity: 0.7; } 100% { transform: translateX(150px); opacity: 0; } }
  @keyframes shimmer { from { transform: translateX(0); } to { transform: translateX(36px); } }
  @keyframes dot { 0%, 100% { opacity: 1; } 50% { opacity: 0.3; } }
  @keyframes pop { from { transform: scale(0.55); opacity: 0; } to { transform: none; opacity: 1; } }
  @keyframes badge { from { transform: translateY(-5px) scale(0); } to { transform: translateY(-5px) scale(1); } }
  @keyframes tick { from { stroke-dashoffset: 12; } to { stroke-dashoffset: 0; } }
</style>
