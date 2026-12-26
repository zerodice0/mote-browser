globalThis.makeReactTodo = function makeReactTodo(React) {
  const h = React.createElement;
  return function Todo() {
    const [draft, setDraft] = React.useState('');
    const [items, setItems] = React.useState([]);
    const [mode, setMode] = React.useState('All');
    const next = React.useRef(0);
    const add = event => {
      event.preventDefault();
      const title = draft.trim();
      if (!title) return;
      const item = {id: ++next.current, title, done: false};
      setItems(current => [...current, item]);
      setDraft('');
    };
    return h(React.Fragment, null,
      h('form', {onSubmit: add},
        h('input', {'aria-label': 'New todo', value: draft, onChange: event => setDraft(event.target.value)}),
        h('button', null, 'Add todo')),
      h('ul', {'aria-label': 'Todos'}, items.filter(item => mode === 'All' || item.done === (mode === 'Completed')).map(item =>
        h('li', {key: item.id},
          h('label', null, h('input', {
            type: 'checkbox', 'aria-label': `Complete ${item.title}`, checked: item.done,
            onChange: event => {
              const done = event.target.checked;
              setItems(current => current.map(row => row.id === item.id ? {...row, done} : row));
            }
          }), ' ', item.title),
          h('button', {type: 'button', 'aria-label': `Delete ${item.title}`, onClick: () => setItems(current => current.filter(row => row.id !== item.id))}, 'Delete')))),
      h('nav', {'aria-label': 'Filters'}, ['All', 'Active', 'Completed'].map(filter =>
        h('button', {type: 'button', key: filter, 'aria-pressed': mode === filter, onClick: () => setMode(filter)}, filter))),
      h('p', {role: 'status'}, `${items.filter(item => !item.done).length} active`));
  };
};
