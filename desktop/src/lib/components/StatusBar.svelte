<script lang="ts">
  // The thin bar along the bottom (OyasumiVR-style): sleep phase on the left,
  // the VR overlay link and the VRChat account on the right. Each chip jumps to
  // where it's managed.
  import { app, goTo } from "$lib/state.svelte";

  const phase = $derived(app.state?.sleep_phase ?? "awake");
  const phaseLabel = $derived(phase === "sleep" ? "Sleeping" : phase === "prepare" ? "Winding down" : "Awake");
  const overlay = $derived(app.state?.overlay_running ?? false);
  const login = $derived(app.vrchatLogin);
</script>

<footer class="bar glass-strong">
  <button class="item phase state-layer" class:sleep={phase === "sleep"} class:prepare={phase === "prepare"} onclick={() => goTo("status")}>
    <svg viewBox="0 0 24 24" width="14" height="14" aria-hidden="true">
      {#if phase === "awake"}
        <path
          fill="currentColor"
          d="M12 7a5 5 0 1 0 0 10 5 5 0 0 0 0-10Zm0-6h-1v3h2V1h-1Zm0 19h-1v3h2v-3h-1ZM1 11v2h3v-2H1Zm19 0v2h3v-2h-3ZM4.2 5.6 5.6 4.2l2.1 2.1-1.4 1.4-2.1-2.1Zm12.1 12.1 1.4-1.4 2.1 2.1-1.4 1.4-2.1-2.1Zm0-11.4 2.1-2.1 1.4 1.4-2.1 2.1-1.4-1.4ZM4.2 18.4l2.1-2.1 1.4 1.4-2.1 2.1-1.4-1.4Z"
        />
      {:else}
        <path fill="currentColor" d="M12.7 2a8 8 0 1 0 9.3 9.3 7 7 0 0 1-9.3-9.3Z" />
      {/if}
    </svg>
    {phaseLabel}
  </button>

  <div class="spacer"></div>

  <button class="item state-layer" title="VR overlay · Settings → General" onclick={() => goTo("settings", "general")}>
    <span class="dot" class:on={overlay} class:warn={!overlay}></span>
    {overlay ? "VR overlay connected" : "VR overlay offline"}
  </button>
  <button class="item state-layer" title="VRChat account · Settings → VRChat Account" onclick={() => goTo("settings", "account")}>
    <span class="dot" class:on={login.logged_in}></span>
    {login.logged_in ? (login.username ?? "Signed in") : "VRChat: not signed in"}
  </button>
</footer>

<style>
  .bar {
    display: flex;
    align-items: center;
    gap: 6px;
    height: 34px;
    padding: 0 10px;
    flex: none;
    border-top: 1px solid hsl(var(--glass-border) / 0.06);
  }
  .spacer {
    flex: 1;
  }
  .item {
    display: inline-flex;
    align-items: center;
    gap: 7px;
    height: 26px;
    padding: 0 10px;
    border-radius: var(--radius-pill);
    color: hsl(var(--muted-foreground));
    font-size: 12px;
    font-weight: 600;
    white-space: nowrap;
    transition: color 0.15s var(--ease);
  }
  .item:hover {
    color: hsl(var(--foreground));
  }
  .item .dot {
    width: 8px;
    height: 8px;
  }
  .phase {
    color: hsl(var(--warn));
  }
  .phase.prepare {
    color: hsl(212 70% 68%);
  }
  .phase.sleep {
    color: hsl(var(--primary));
  }
</style>
