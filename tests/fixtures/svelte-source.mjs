export default String.raw`
<script>
  let draft = $state('');
  let items = $state([]);
  let mode = $state('All');
  let next = 0;
  let visible = $derived(items.filter(item => mode === 'All' || item.done === (mode === 'Completed')));
  function add(event) {
    event.preventDefault();
    const title = draft.trim();
    if (!title) return;
    items = [...items, {id: ++next, title, done: false}];
    draft = '';
  }
</script>
<form onsubmit={add}>
  <input aria-label="New todo" bind:value={draft}>
  <button>Add todo</button>
</form>
<ul aria-label="Todos">
  {#each visible as item (item.id)}
    <li><label><input type="checkbox" aria-label={'Complete ' + item.title} checked={item.done}
      onchange={event => { item.done = event.target.checked; }}> {item.title}</label>
      <button type="button" aria-label={'Delete ' + item.title} onclick={() => { items = items.filter(row => row.id !== item.id); }}>Delete</button>
    </li>
  {/each}
</ul>
<nav aria-label="Filters">
  {#each ['All', 'Active', 'Completed'] as filter}
    <button type="button" aria-pressed={mode === filter} onclick={() => { mode = filter; }}>{filter}</button>
  {/each}
</nav>
<p role="status">{items.filter(item => !item.done).length} active</p>
`;
