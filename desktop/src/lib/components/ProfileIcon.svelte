<script lang="ts">
  import { ICON_PATHS } from "$lib/profiles";
  import type { ProfileIcon } from "$lib/types";
  interface Props {
    icon: ProfileIcon;
    size?: number;
  }
  let { icon, size = 20 }: Props = $props();
</script>

<svg viewBox="0 0 24 24" width={size} height={size} aria-hidden="true">
  <path fill="currentColor" d={ICON_PATHS[icon]} />
</svg>
