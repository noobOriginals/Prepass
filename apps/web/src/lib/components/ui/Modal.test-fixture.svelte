<script lang="ts">
  // Test fixture for Modal.mount.test.ts — owns an `open` state and renders
  // <Modal bind:open>. The "close externally" button flips `open` from
  // OUTSIDE the Modal (caller-driven close); onclose firings are counted
  // and exposed via the data-closed attribute. Not imported by the app.
  import Modal from './Modal.svelte';

  let open = $state(true);
  let closedCount = $state(0);

  function closeExternally(): void {
    open = false;
  }
</script>

<div data-testid="modal-fixture" data-closed={closedCount}>
  <Modal bind:open onclose={() => (closedCount += 1)} title="Fixture modal">
    <button type="button" id="modal-fixture-inner">inner button</button>
  </Modal>
  <button type="button" onclick={closeExternally}>close externally</button>
</div>