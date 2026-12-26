"use strict";

/* The screens shown while the vault is not open: first start, locked and
 * reset. */

const lockBox = document.getElementById("lock");
let lockShown = null;

function showLock(state) {
  const which = !state.ready ? "problem" : state.vault;
  lockBox.hidden = false;
  // A change elsewhere must not wipe what the person is typing.
  if (lockShown !== which) {
    lockShown = which;
    if (which === "new") createCard();
    else if (which === "locked") unlockCard();
    else problemCard(state);
  }
  const waiting = document.getElementById("waiting");
  if (waiting) {
    const n = state.pending.filter((q) => q.kind === "unlock").length;
    setText(waiting, n ? "An agent is waiting for you to unlock." : "");
  }
}

function hideLock() {
  if (lockShown === null) return;
  lockShown = null;
  lockBox.hidden = true;
  lockBox.replaceChildren();
}

function card(title, ...children) {
  const el = h("section", { className: "card lockcard" }, appMark(), h("h1", {}, title), ...children);
  lockBox.replaceChildren(el);
  return el;
}

function problemCard(state) {
  card("agentkeys cannot start",
    h("p", {}, state.problem ?? "The data could not be opened."),
    h("button", { type: "button", className: "primary wide", onclick: () => invoke("retry").then(refresh) }, "Try again"));
}

/** A form with one main button. `act` throws the words to show. */
function lockForm(action, busy, fields, act) {
  const error = h("p", { className: "bad", role: "alert" });
  const go = h("button", { className: "primary wide" }, action);
  const form = h("form", { onsubmit: async (e) => {
    e.preventDefault();
    error.textContent = "";
    go.disabled = true;
    go.textContent = busy;
    try {
      await act();
      form.reset();
      await refresh();
    } catch (err) {
      error.textContent = String(err);
    }
    go.disabled = false;
    go.textContent = action;
  } }, ...fields, error, go);
  return form;
}

function createCard() {
  const first = passwordInput("new-password");
  const second = passwordInput("new-password");
  card("Create your password",
    h("p", { className: "dim" }, "It protects your keys on this computer. Nobody can recover it, so keep it safe."),
    lockForm("Create password", "Creating...", [
      h("label", {}, "Password ", h("span", { className: "dim" }, "At least 10 characters, not a common one"), first),
      h("label", {}, "Type it again", second),
    ], async () => {
      const [password, again] = [first.value, second.value];
      if ([...password].length < 10) throw "Use at least 10 characters.";
      if (password !== again) throw "The two passwords are not the same.";
      first.value = second.value = "";
      try {
        // The core says why a password is too weak.
        await invoke("create_vault", { password });
      } catch (e) {
        first.focus();
        throw e;
      }
    }));
  first.focus();
}

function unlockCard() {
  const password = passwordInput("current-password");
  card("agentkeys is locked",
    h("p", { className: "dim" }, "Agents cannot use any key until you unlock."),
    h("p", { id: "waiting", className: "waiting", role: "status" }),
    lockForm("Unlock", "Unlocking...", [h("label", {}, "Password", password)], async () => {
      const value = password.value;
      password.value = "";
      try {
        await invoke("unlock", { password: value });
      } catch (e) {
        password.focus();
        throw e;
      }
    }),
    h("button", { type: "button", className: "link", onclick: resetFirst }, "Forgot password?"));
  password.focus();
}

function resetFirst() {
  const back = h("button", { type: "button", onclick: unlockCard }, "Back");
  card("Reset agentkeys",
    h("p", {}, "Your password cannot be recovered. The only way back in is to reset."),
    h("p", {}, "A reset deletes ", h("b", {}, "all stored key values"), "."),
    h("p", {}, "Names, addresses and roles stay. You must enter each key again, and connect your agents again: their old tokens stop working."),
    h("div", { className: "row end" }, back, h("span", { className: "grow" }),
      h("button", { type: "button", onclick: resetSecond }, "Continue")));
  back.focus();
}

function resetSecond() {
  const error = h("p", { className: "bad", role: "alert" });
  const go = h("button", { type: "button", className: "destroy", disabled: true, onclick: async () => {
    go.disabled = true;
    try {
      // Listed for connecting again once there is a password.
      reconnected.clear();
      reconnect = (await invoke("reset_vault")) ?? [];
      await refresh();
    } catch (e) {
      error.textContent = String(e);
      go.disabled = false;
    }
  } }, "Delete and reset");
  const sure = h("input", { type: "checkbox", onchange: () => (go.disabled = !sure.checked) });
  const back = h("button", { type: "button", onclick: unlockCard }, "Cancel");
  card("Delete all stored values?",
    h("p", {}, "This cannot be undone."),
    h("label", { className: "check" }, sure, "I understand that all stored key values are deleted"),
    error,
    h("div", { className: "row end spread" }, back, go));
  back.focus();
}
