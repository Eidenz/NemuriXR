<script lang="ts">
  // Title-bar pill: which night profile the live settings are (or "Custom").
  // Profiles snapshot nearly every tab, so this is the one global place for it.
  import { app, goTo } from "$lib/state.svelte";
  import ProfileIcon from "$lib/components/ProfileIcon.svelte";
  import { activeProfile } from "$lib/profiles";

  const active = $derived(app.config ? activeProfile(app.config) : -1);
  const profile = $derived(active >= 0 && app.config ? app.config.profiles[active] : null);
  const count = $derived(app.config?.profiles.length ?? 0);
</script>

{#if count}
  <button class="badge state-layer" class:on={profile !== null} title="Night profiles" onclick={() => goTo("vrchat", "profiles")}>
    {#if profile}
      <ProfileIcon icon={profile.icon} size={14} />
      <span>{profile.name}</span>
    {:else}
      <span class="dot"></span>
      <span>Custom</span>
    {/if}
  </button>
{/if}

<style>
  .badge {
    display: inline-flex;
    align-items: center;
    gap: 7px;
    height: 30px;
    padding: 0 12px;
    border-radius: var(--radius-pill);
    background: hsl(var(--glass-bg) / 0.55);
    border: 1px solid hsl(var(--glass-border) / 0.08);
    color: hsl(var(--muted-foreground));
    font-size: 12.5px;
    font-weight: 600;
    max-width: 280px;
  }
  .badge span {
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .badge.on {
    color: hsl(var(--primary));
    border-color: hsl(var(--primary) / 0.35);
    background: hsl(var(--primary) / 0.12);
  }
  .dot {
    flex: none;
    width: 8px;
    height: 8px;
    border-radius: 50%;
    background: hsl(var(--muted-foreground) / 0.6);
  }
</style>
