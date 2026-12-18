"use strict";
// WowStyle1 dropdown on top of a native <select>. The <select> stays the source of truth (value,
// options, disabled, change events), so the rest of the app reads and writes it as before; this
// file only draws it with the original textures and opens a game-style menu instead of the OS list.
(() => {
  let openMenu = null;

  function close(state, focus) {
    if (!state.list.hidden) {
      state.list.hidden = true;
      state.button.setAttribute("aria-expanded", "false");
      state.root.dataset.open = "false";
    }
    if (openMenu === state) openMenu = null;
    if (focus) state.button.focus();
  }

  function render(state) {
    const { select, button, label } = state;
    const option = select.selectedOptions[0];
    label.textContent = option ? option.textContent : "";
    button.disabled = select.disabled;
    state.root.dataset.disabled = String(select.disabled);
    if (!state.list.hidden) build(state);
  }

  function build(state) {
    const items = [];
    const make = (option) => {
      const item = document.createElement("li");
      item.className = "menu-item dropdown-option";
      item.setAttribute("role", "option");
      item.id = state.select.id + "-opt-" + option.index;
      item.dataset.index = String(option.index);
      item.textContent = option.textContent;
      item.setAttribute("aria-selected", String(option.selected));
      if (option.disabled) item.setAttribute("aria-disabled", "true");
      return item;
    };
    for (const child of state.select.children) {
      if (child.tagName === "OPTGROUP") {
        const head = document.createElement("li");
        head.className = "dropdown-group";
        head.setAttribute("role", "presentation");
        head.textContent = child.label;
        items.push(head);
        for (const option of child.children) items.push(make(option));
      } else {
        items.push(make(child));
      }
    }
    state.list.replaceChildren(...items);
  }

  function enabledOptions(state) {
    return [...state.list.querySelectorAll('[role="option"]:not([aria-disabled="true"])')];
  }

  function setActive(state, item) {
    for (const node of state.list.querySelectorAll("[data-active]")) delete node.dataset.active;
    if (!item) { state.button.removeAttribute("aria-activedescendant"); return; }
    item.dataset.active = "true";
    state.button.setAttribute("aria-activedescendant", item.id);
    item.scrollIntoView({ block: "nearest" });
  }

  function open(state) {
    if (state.select.disabled) return;
    if (openMenu && openMenu !== state) close(openMenu, false);
    build(state);
    state.list.hidden = false;
    state.root.dataset.open = "true";
    state.button.setAttribute("aria-expanded", "true");
    openMenu = state;
    // Open upwards when there is no room below (the window is short).
    const box = state.button.getBoundingClientRect();
    state.list.dataset.up = String(box.bottom + state.list.offsetHeight + 8 > innerHeight && box.top > state.list.offsetHeight + 8);
    setActive(state, state.list.querySelector('[aria-selected="true"]') || enabledOptions(state)[0]);
  }

  function choose(state, item) {
    if (!item || item.getAttribute("aria-disabled") === "true") return;
    const index = Number(item.dataset.index);
    const changed = state.select.selectedIndex !== index;
    state.select.selectedIndex = index;
    close(state, true);
    render(state);
    if (changed) state.select.dispatchEvent(new Event("change", { bubbles: true }));
  }

  function enhance(select) {
    const root = document.createElement("div");
    root.className = "dropdown";
    root.dataset.open = "false";
    const button = document.createElement("button");
    button.type = "button";
    button.className = "dropdown-button";
    button.setAttribute("role", "combobox");
    button.setAttribute("aria-haspopup", "listbox");
    button.setAttribute("aria-expanded", "false");
    const labelFor = document.querySelector(`label[for="${select.id}"]`);
    if (labelFor) {
      labelFor.id ||= select.id + "-label";
      button.setAttribute("aria-labelledby", labelFor.id);
      labelFor.htmlFor = select.id + "-button";
    }
    button.id = select.id + "-button";
    const label = document.createElement("span");
    label.className = "dropdown-text";
    const arrow = document.createElement("span");
    arrow.className = "dropdown-arrow";
    arrow.setAttribute("aria-hidden", "true");
    button.append(label, arrow);
    const list = document.createElement("ul");
    list.className = "menu dropdown-list";
    list.id = select.id + "-list";
    list.setAttribute("role", "listbox");
    list.hidden = true;
    button.setAttribute("aria-controls", list.id);
    select.hidden = true;
    select.tabIndex = -1;
    select.after(root);
    root.append(button, list);
    const state = { select, root, button, label, list };

    button.addEventListener("click", () => (list.hidden ? open(state) : close(state, false)));
    list.addEventListener("pointerdown", (event) => event.preventDefault());
    list.addEventListener("click", (event) => choose(state, (event.target instanceof Element ? event.target : event.target?.parentElement)?.closest('[role="option"]')));
    list.addEventListener("pointermove", (event) => {
      const item = (event.target instanceof Element ? event.target : event.target?.parentElement)?.closest('[role="option"]:not([aria-disabled="true"])');
      if (item && !item.dataset.active) setActive(state, item);
    });
    button.addEventListener("keydown", (event) => {
      const items = enabledOptions(state);
      const current = list.querySelector("[data-active]");
      const at = items.indexOf(current);
      if (event.key === "ArrowDown" || event.key === "ArrowUp") {
        event.preventDefault();
        if (list.hidden) { open(state); return; }
        const next = items[Math.max(0, Math.min(items.length - 1, at + (event.key === "ArrowDown" ? 1 : -1)))];
        setActive(state, next);
      } else if (event.key === "Home" || event.key === "End") {
        if (list.hidden) return;
        event.preventDefault();
        setActive(state, event.key === "Home" ? items[0] : items[items.length - 1]);
      } else if (event.key === "Enter" || event.key === " ") {
        event.preventDefault();
        if (list.hidden) open(state); else choose(state, current);
      } else if (event.key === "Escape" && !list.hidden) {
        event.preventDefault();
        event.stopPropagation();
        close(state, true);
      } else if (event.key === "Tab" && !list.hidden) {
        close(state, false);
      }
    });
    select.addEventListener("change", () => render(state));
    new MutationObserver(() => render(state)).observe(select, { childList: true, subtree: true, attributes: true, characterData: true });
    select.wowRefresh = () => render(state);
    render(state);
    return state;
  }

  document.addEventListener("pointerdown", (event) => {
    if (openMenu && !openMenu.root.contains(event.target)) close(openMenu, false);
  });
  window.addEventListener("blur", () => openMenu && close(openMenu, false));
  window.addEventListener("resize", () => openMenu && close(openMenu, false));

  window.WowDropdown = { enhanceAll: () => document.querySelectorAll("select.wow-select").forEach(enhance) };
})();
