<script lang="ts">
  import AddressField from "../components/AddressField.svelte";

  let { compact = false, isTopBar = false }: { compact?: boolean; isTopBar?: boolean } = $props();
</script>

<AddressField {compact} {isTopBar}>
  {#snippet trailing(page)}
    <output data-trailing>{JSON.stringify(page)}</output>
  {/snippet}
</AddressField>
