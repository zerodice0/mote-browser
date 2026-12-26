# 오프라인 시험용 프레임워크

HTML은 로컬 파일만 불러옵니다. 아래에 버전과 라이선스를 기록했으며, 라이선스 원문은 같은 디렉터리에 있습니다.

| 파일 | 원본 | 라이선스 |
| --- | --- | --- |
| `react-18.js`, `react-dom-18.js` | jsDelivr `react@18.3.1/umd/react.production.min.js`, `react-dom@18.3.1/umd/react-dom.production.min.js` | MIT |
| `react-19.js` | jsDelivr `react@19.2.0`, `react-dom@19.2.0`, `scheduler@0.27.0`의 `cjs/*.production.js` | MIT |
| `vue.js` | jsDelivr `vue@3.5.22/dist/vue.global.prod.js` | MIT |
| `svelte-app.js` | Svelte `5.39.6`로 `../svelte-source.mjs`를 컴파일하고 런타임(`esm-env` 1.2.2, `clsx` 2.1.1 포함)을 번들링 | MIT |
| `jquery.js` | jsDelivr `jquery@3.7.1/dist/jquery.min.js` | MIT |
| `htmx.js` | jsDelivr `htmx.org@2.0.7/dist/htmx.min.js` | BSD-0-Clause |
| `alpine.js` | jsDelivr `alpinejs@3.15.0/dist/cdn.min.js`(Vue 반응성 런타임 포함) | MIT |
| `lit.js` | jsDelivr `gh/lit/dist@3.3.1/core/lit-core.min.js` | BSD-3-Clause |

`react-19.js`는 React 기본 객체와 `react-dom/client`의 `createRoot`를, `svelte-app.js`는 `#app`에 마운트하는 진입점을 담은 단일 ESM 파일입니다. 둘 다 esbuild 0.25.12로 생성했으며 시험을 실행할 때는 빌드하지 않습니다.
