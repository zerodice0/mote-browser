import {LitElement, html} from '/vendor/lit.js';

class TodoFixture extends LitElement {
  static properties = {draft: {state: true}, items: {state: true}, mode: {state: true}};

  constructor() {
    super();
    this.draft = '';
    this.items = [];
    this.mode = 'All';
  }

  add(event) {
    event.preventDefault();
    const title = this.draft.trim();
    if (!title) return;
    this.items = [...this.items, {title, done: false}];
    this.draft = '';
  }

  render() {
    return html`
      <form @submit=${this.add}>
        <input aria-label="New todo" .value=${this.draft} @input=${event => { this.draft = event.target.value; }}>
        <button>Add todo</button>
      </form>
      <ul aria-label="Todos">
        ${this.items.filter(item => this.mode === 'All' || item.done === (this.mode === 'Completed')).map(item => html`
          <li><label><input type="checkbox" aria-label=${`Complete ${item.title}`} .checked=${item.done}
            @change=${event => { this.items = this.items.map(row => row === item ? {...row, done: event.target.checked} : row); }}>
            ${item.title}</label>
            <button type="button" aria-label=${`Delete ${item.title}`} @click=${() => { this.items = this.items.filter(row => row !== item); }}>Delete</button>
          </li>`)}
      </ul>
      <nav aria-label="Filters">
        ${['All', 'Active', 'Completed'].map(filter => html`<button type="button" aria-pressed=${String(this.mode === filter)} @click=${() => { this.mode = filter; }}>${filter}</button>`)}
      </nav>
      <p role="status">${this.items.filter(item => !item.done).length} active</p>`;
  }
}

customElements.define('todo-fixture', TodoFixture);
