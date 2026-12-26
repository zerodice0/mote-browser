import {sentinel} from './dep.mjs';
steps.push(document.querySelector('#last') && sentinel === 'import ran' ? 'module' : 'module too early');
