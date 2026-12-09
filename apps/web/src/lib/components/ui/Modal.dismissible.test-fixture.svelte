<script lang="ts">
  // Test fixture for Modal.dismissible.test.ts (Phase 14 review).
  //
  // Mirrors Modal.test-fixture.svelte but pins `dismissible={false}` — the
  // admin password-reset pattern (modal must survive Escape/backdrop while a
  // request is in flight). The "close externally" button still flips `open`
  // from OUTSIDE the Modal, proving external closes are unaffected by
  // `dismissible`. onclose firings are counted via data-closed.
  import Modal from './Modal.svelte';

  let open = $state(true);
  let closedCount = $state(0);

  function closeExternally(): void {
    open = false;
  }
</script>

<div data-testid="modal-fixture" data-closed={closedCount}>
  <Modal bind:open dismissible={false} onclose={() => (closedCount += 1)} title="Fixture modal">
    <button type="button" id="modal-fixture-inner">inner button</button>
  </Modal>
  <button type="button" onclick={closeExternally}>close externally</button>
</div>