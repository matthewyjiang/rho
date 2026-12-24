// Runs in every document before the page's own scripts, and reports what the
// Console domain does not: uncaught exceptions and unhandled rejections. The
// page must not be able to tell it is here, or stop it:
// - it takes every function it needs before the page can replace it;
// - it leaves no global and changes no built-in;
// - it reads a value the page made only where no code of the page's can run,
//   and never an error's `stack`, which V8 builds, and keeps, on first read.
(() => {
  'use strict';
  const uncurry = Function.prototype.call.bind(Function.prototype.bind, Function.prototype.call);
  const own = Object.getOwnPropertyDescriptor;
  const cutOff = Object.setPrototypeOf;
  const getter = (prototype, name) => uncurry(own(prototype, name).get);
  const message = getter(ErrorEvent.prototype, 'message');
  const file = getter(ErrorEvent.prototype, 'filename');
  const line = getter(ErrorEvent.prototype, 'lineno');
  const column = getter(ErrorEvent.prototype, 'colno');
  const reasonOf = getter(PromiseRejectionEvent.prototype, 'reason');
  const when = getter(Event.prototype, 'timeStamp');
  const isError = Error.isError ?? (() => false);
  const text = String;
  const quote = JSON.stringify;
  const debug = console.debug.bind(console);
  // A window can outlive its first, blank document, listeners and all, and
  // then two runs of this report each event, one right after the other. rho
  // drops the second, which it knows by its run and the event's time.
  const run = Math.random();

  // JSON put together from primitives, since `JSON.stringify` of an object
  // looks up `toJSON`, which the page can define.
  const report = (kind, event, message, at) =>
    debug(
      'MARKER{"run":' + run + ',"time":' + when(event) + ',"kind":"' + kind +
        '","document":' + quote(location.href) +
        (message === undefined ? '' : ',"message":' + quote(message)) +
        (at === undefined ? '' : ',"at":' + at) + '}',
    );

  // Why a promise was rejected, when that can be read unnoticed: a primitive,
  // or an error's own message that is plain data.
  const describe = (reason) => {
    if (reason === null || (typeof reason !== 'object' && typeof reason !== 'function')) {
      return text(reason);
    }
    if (!isError(reason)) return undefined;
    const property = own(reason, 'message');
    if (property === undefined) return undefined;
    // So that reading a field it lacks finds nothing of the page's.
    cutOff(property, null);
    return typeof property.value === 'string' ? property.value : undefined;
  };

  const onError = (event) => {
    if (!event.isTrusted) return;
    try {
      report('exception', event, message(event),
        '{"url":' + quote(file(event)) + ',"line":' + line(event) + ',"column":' + column(event) + '}');
    } catch {
      // A resource that failed to load, which the Log domain reports.
    }
  };
  const onRejection = (event) => {
    if (event.isTrusted) report('rejection', event, describe(reasonOf(event)));
  };
  const add = EventTarget.prototype.addEventListener.bind(window);
  const listen = () => {
    add('error', onError, true);
    add('unhandledrejection', onRejection, true);
  };
  listen();
  // `document.open()` removes a window's listeners along with the document's
  // children. Adding one that is still there does nothing. This runs only
  // once the script that opened the document yields, and not at all in a
  // popup another window writes, so errors there go unreported. Running this
  // whole script again would catch some, but after the page's own code, which
  // could tell.
  const observer = new MutationObserver(listen);
  observer.observe(document, { childList: true });
})();
