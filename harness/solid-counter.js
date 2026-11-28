// Solid 2.0.4's counter, as babel-preset-solid (dom mode) compiles this JSX (the comparison size.mjs builds):
//   function App() { const [count, setCount] = createSignal(0);
//     return <div class="counter"><span>count: {count()}</span><button onClick={() => setCount(c => c + 1)}>+1</button></div>; }
//   render(App, document.getElementById("app"));
import { template as _$template, insert as _$insert, delegateEvents as _$delegateEvents, render } from "@solidjs/web";
import { createSignal } from "solid-js";
const _tmpl$ = /*#__PURE__*/ _$template(`<div class=counter><span>count: </span><button>+1`);
function App() {
  const [count, setCount] = createSignal(0);
  return (() => {
    const _el$ = _tmpl$(), _el$2 = _el$.firstChild, _el$4 = _el$2.nextSibling;
    _el$4.$$click = () => setCount((c) => c + 1);
    _$insert(_el$2, count, null);
    return _el$;
  })();
}
render(App, document.getElementById("app"));
_$delegateEvents(["click"]);
