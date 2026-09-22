<script lang="ts">
  import { app, save } from "$lib/state.svelte";
  import GlassCard from "$lib/components/GlassCard.svelte";
  import ProfileIcon from "$lib/components/ProfileIcon.svelte";
  import { activeProfile, applyProfile, describeProfile, profileFromConfig, PROFILE_ICONS } from "$lib/profiles";
  import type { ProfileIcon as Icon } from "$lib/types";

  const active = $derived(app.config ? activeProfile(app.config) : -1);
  const nameOf = (id: string) => app.vrchatFriends.find((f) => f.id === id)?.display_name ?? app.friendNames[id] ?? id;

  /** Which profile's icon picker is open. */
  let picking = $state<number | null>(null);
  /** Delete is armed for this profile (second click confirms). */
  let armed = $state<number | null>(null);
  let armTimer: ReturnType<typeof setTimeout> | undefined;
  /** The name input to focus (a freshly created profile). */
  let focusName = $state<number | null>(null);

  function focusWhen(node: HTMLInputElement, i: number) {
    if (focusName === i) {
      node.focus();
      node.select();
      focusName = null;
    }
  }

  function create() {
    if (!app.config) return;
    const n = app.config.profiles.length + 1;
    const used = new Set(app.config.profiles.map((p) => p.icon));
    const icon: Icon = PROFILE_ICONS.find((i) => !used.has(i.id))?.id ?? "moon";
    app.config.profiles.push(profileFromConfig(app.config, `Profile ${n}`, icon));
    focusName = app.config.profiles.length - 1;
    save();
  }
  function apply(i: number) {
    if (!app.config) return;
    applyProfile(app.config, i);
    save();
  }
  function update(i: number) {
    if (!app.config) return;
    const p = app.config.profiles[i];
    app.config.profiles[i] = profileFromConfig(app.config, p.name, p.icon);
    save();
  }
  function remove(i: number) {
    if (!app.config) return;
    if (armed !== i) {
      armed = i;
      clearTimeout(armTimer);
      armTimer = setTimeout(() => (armed = null), 3000);
      return;
    }
    armed = null;
    app.config.profiles.splice(i, 1);
    if (picking === i) picking = null;
    save();
  }
  function setIcon(i: number, icon: Icon) {
    if (!app.config) return;
    app.config.profiles[i].icon = icon;
    picking = null;
    save();
  }
</script>

<GlassCard
  title="Night Profiles"
  desc="Some nights the door's open and your status follows the room; other nights it's whitelist only, screen off, mic muted. A profile is a snapshot of everything that changes night to night — VRChat automations, brightness & fans, audio, sleep schedule & detection, sleeping pose, safety net, OSC and commands — so you can pick tonight's mood in the headset with a single tap. Calibrated sleep poses and connection settings stay as they are."
>
  {#if app.config}
    {@const profiles = app.config.profiles}
    <div class="tonight" class:custom={active < 0}>
      {#if active >= 0}
        <ProfileIcon icon={profiles[active].icon} size={22} />
        <div class="txt">
          <span class="t">Tonight: {profiles[active].name}</span>
          <span class="d">These are the settings in effect right now.</span>
        </div>
      {:else}
        <span class="dot"></span>
        <div class="txt">
          <span class="t">Custom settings</span>
          <span class="d">
            {profiles.length
              ? "The current settings don't match any saved profile."
              : "Set everything up the way you like for one kind of night, then save it as your first profile."}
          </span>
        </div>
        <button class="btn filled state-layer" onclick={create}>Save as profile</button>
      {/if}
    </div>

    {#if profiles.length}
      <ul class="list">
        {#each profiles as p, i (i)}
          <li class="profile glass" class:active={i === active}>
            <button class="icon state-layer" title="Change icon" onclick={() => (picking = picking === i ? null : i)}>
              <ProfileIcon icon={p.icon} size={26} />
            </button>
            <div class="body">
              <input class="name" type="text" bind:value={p.name} onchange={save} use:focusWhen={i} aria-label="Profile name" />
              <ul class="lines">
                {#each describeProfile(p, nameOf) as line, k (k)}
                  <li>{line}</li>
                {/each}
              </ul>
              {#if picking === i}
                <div class="icons">
                  {#each PROFILE_ICONS as ic (ic.id)}
                    <button class="pick state-layer" class:on={ic.id === p.icon} title={ic.label} onclick={() => setIcon(i, ic.id)}>
                      <ProfileIcon icon={ic.id} size={20} />
                    </button>
                  {/each}
                </div>
              {/if}
            </div>
            <div class="actions">
              {#if i === active}
                <span class="chip on">Active</span>
              {:else}
                <button class="btn filled state-layer" onclick={() => apply(i)}>Apply</button>
                <button class="btn tonal state-layer" title="Overwrite this profile with the current settings" onclick={() => update(i)}>Update</button>
              {/if}
              <button class="del" class:armed={armed === i} onclick={() => remove(i)}>
                {armed === i ? "Really delete?" : "Delete"}
              </button>
            </div>
          </li>
        {/each}
      </ul>
      <div class="foot">
        <button class="btn tonal state-layer" onclick={create}>+ New profile from current settings</button>
        <span class="hint">“Update” overwrites a profile with everything that's set right now.</span>
      </div>
    {/if}
  {/if}
</GlassCard>

<style>
  .tonight {
    display: flex;
    align-items: center;
    gap: 14px;
    padding: 14px 16px;
    border-radius: var(--radius-m);
    background: hsl(var(--primary) / 0.14);
    border: 1px solid hsl(var(--primary) / 0.28);
    color: hsl(var(--primary));
  }
  .tonight.custom {
    background: hsl(var(--glass-bg) / 0.5);
    border-color: hsl(var(--glass-border) / 0.08);
    color: hsl(var(--muted-foreground));
  }
  .tonight .txt {
    display: flex;
    flex-direction: column;
    gap: 3px;
    flex: 1;
    min-width: 0;
  }
  .tonight .t {
    font-weight: 700;
    font-size: 14.5px;
    color: hsl(var(--foreground));
  }
  .tonight .d {
    font-size: 12.5px;
    color: hsl(var(--muted-foreground));
    line-height: 1.4;
  }
  .dot {
    width: 10px;
    height: 10px;
    border-radius: 50%;
    background: hsl(var(--muted-foreground) / 0.6);
    flex: none;
  }
  .list {
    list-style: none;
    margin: 16px 0 0;
    padding: 0;
    display: flex;
    flex-direction: column;
    gap: 10px;
  }
  .profile {
    display: flex;
    align-items: flex-start;
    gap: 14px;
    padding: 14px 16px;
    border-radius: var(--radius-m);
    transition: border-color 0.15s var(--ease);
  }
  .profile.active {
    border-color: hsl(var(--primary) / 0.45);
  }
  .icon {
    flex: none;
    width: 46px;
    height: 46px;
    border-radius: var(--radius-m);
    display: grid;
    place-items: center;
    background: hsl(var(--primary) / 0.14);
    color: hsl(var(--primary));
  }
  .body {
    flex: 1;
    min-width: 0;
    display: flex;
    flex-direction: column;
    gap: 6px;
  }
  .name {
    width: 100%;
    max-width: 320px;
    height: 32px;
    padding: 0 8px;
    margin-left: -8px;
    border-radius: var(--radius-s);
    border: 1px solid transparent;
    background: transparent;
    color: hsl(var(--foreground));
    font: inherit;
    font-weight: 700;
    font-size: 15px;
  }
  .name:hover {
    border-color: hsl(var(--glass-border) / 0.12);
  }
  .name:focus {
    outline: none;
    border-color: hsl(var(--primary) / 0.6);
    background: hsl(var(--glass-bg) / 0.5);
  }
  .lines {
    list-style: none;
    margin: 0;
    padding: 0;
    display: flex;
    flex-direction: column;
    gap: 2px;
    color: hsl(var(--muted-foreground));
    font-size: 12.5px;
    line-height: 1.45;
  }
  .icons {
    display: flex;
    gap: 6px;
    margin-top: 6px;
  }
  .pick {
    width: 36px;
    height: 36px;
    border-radius: var(--radius-s);
    display: grid;
    place-items: center;
    color: hsl(var(--muted-foreground));
    background: hsl(var(--glass-bg) / 0.5);
    border: 1px solid hsl(var(--glass-border) / 0.08);
  }
  .pick.on {
    color: hsl(var(--primary-foreground));
    background: hsl(var(--primary));
    border-color: transparent;
  }
  .actions {
    flex: none;
    display: flex;
    flex-direction: column;
    align-items: stretch;
    gap: 6px;
    min-width: 120px;
  }
  .actions .btn {
    height: 34px;
    padding: 0 16px;
    font-size: 13px;
  }
  .chip.on {
    justify-content: center;
    height: 34px;
    color: hsl(var(--primary));
    border-color: hsl(var(--primary) / 0.4);
    background: hsl(var(--primary) / 0.12);
  }
  .del {
    height: 30px;
    border-radius: var(--radius-pill);
    color: hsl(var(--muted-foreground));
    font-size: 12.5px;
    font-weight: 600;
    transition: color 0.15s var(--ease), background 0.15s var(--ease);
  }
  .del:hover {
    color: hsl(0 80% 72%);
  }
  .del.armed {
    color: #fff;
    background: hsl(0 70% 52%);
  }
  .foot {
    display: flex;
    align-items: center;
    gap: 14px;
    margin-top: 14px;
    flex-wrap: wrap;
  }
  .hint {
    color: hsl(var(--muted-foreground));
    font-size: 12.5px;
  }
</style>
