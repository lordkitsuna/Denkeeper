// Denkeeper web UI: the few things plain HTML can't do (D5, D29).
"use strict";

(function () {
  document.addEventListener("DOMContentLoaded", function () {
    // The small screens' drawer: the button says whether it is open, and
    // the scrim behind it or Escape closes it.
    const sidebarButton = document.getElementById("sidebar-toggle");
    const scrim = document.getElementById("sidebar-scrim");
    const setSidebar = function (open) {
      document.body.classList.toggle("sidebar-open", open);
      if (sidebarButton) {
        sidebarButton.setAttribute("aria-expanded", open ? "true" : "false");
      }
      if (scrim) {
        scrim.hidden = !open;
      }
    };
    if (sidebarButton) {
      sidebarButton.addEventListener("click", function () {
        setSidebar(!document.body.classList.contains("sidebar-open"));
      });
    }
    if (scrim) {
      scrim.addEventListener("click", function () {
        setSidebar(false);
      });
    }
    document.addEventListener("keydown", function (event) {
      if (event.key === "Escape" && document.body.classList.contains("sidebar-open")) {
        setSidebar(false);
        if (sidebarButton) {
          sidebarButton.focus();
        }
      }
    });

    // One stream of /events per page, opened only when something on the
    // page listens to it, and closed while the page is hidden or left:
    // over HTTP/1.1 a browser keeps about six connections to a server,
    // and a stream in every open tab would leave the pages' fetches
    // waiting. Back in view it opens again and every listener runs once,
    // for what it missed.
    const base = document.body.dataset.base || "";
    let stream = null;
    const listeners = [];
    const attach = function (listener) {
      for (const name of listener.names) {
        stream.addEventListener(name, listener.handler);
      }
    };
    const open = function () {
      if (stream !== null || listeners.length === 0 || document.hidden) {
        return false;
      }
      stream = new EventSource(base + "/events");
      for (const listener of listeners) {
        attach(listener);
      }
      return true;
    };
    const close = function () {
      if (stream !== null) {
        stream.close();
        stream = null;
      }
    };
    const reopen = function () {
      if (open()) {
        for (const listener of listeners) {
          listener.handler();
        }
      }
    };
    const listen = function (names, handler) {
      if (!window.EventSource) {
        return;
      }
      const listener = { names: names, handler: handler };
      listeners.push(listener);
      if (stream === null) {
        open();
      } else {
        attach(listener);
      }
    };
    document.addEventListener("visibilitychange", function () {
      if (document.hidden) {
        close();
      } else {
        reopen();
      }
    });
    window.addEventListener("pagehide", close);
    window.addEventListener("pageshow", function (event) {
      // Back from the browser's page cache, which pagehide closed it for.
      if (event.persisted) {
        reopen();
      }
    });

    // Live sections: a `data-live` block is fetched again when the server
    // announces its topic on /events, at most every half second (so a
    // steady stream of changes still shows; skipped while a menu in it is
    // open or one of its fields is in use, so a half-filled form isn't
    // swept away), and every `data-live-every` seconds as well, for a page
    // whose words age (an import that stopped moving).
    const live = document.querySelector("[data-live]");
    if (live && window.EventSource) {
      const topic = live.dataset.live;
      let timer = null;
      const editing = function () {
        const field = document.activeElement;
        return field !== null && live.contains(field) &&
          field.matches("select, textarea, input:not([type=checkbox]):not([type=radio])");
      };
      const refresh = function () {
        timer = null;
        if (live.querySelector("details[open]") || editing()) {
          timer = setTimeout(refresh, 2000);
          return;
        }
        fetch(window.location.href, { credentials: "same-origin" })
          .then(function (response) {
            return response.ok ? response.text() : null;
          })
          .then(function (html) {
            if (!html) {
              return;
            }
            const next = new DOMParser()
              .parseFromString(html, "text/html")
              .querySelector('[data-live="' + topic + '"]');
            if (next) {
              live.innerHTML = next.innerHTML;
              if (live.dataset.liveEvery !== next.dataset.liveEvery) {
                if (next.dataset.liveEvery) {
                  live.dataset.liveEvery = next.dataset.liveEvery;
                } else {
                  delete live.dataset.liveEvery;
                }
                tick();
              }
            }
          })
          .catch(function () {});
      };
      listen([topic, "all"], function () {
        if (timer === null) {
          timer = setTimeout(refresh, 500);
        }
      });
      let ticker = null;
      const tick = function () {
        clearInterval(ticker);
        ticker = null;
        const every = Number(live.dataset.liveEvery || 0);
        if (every > 0) {
          ticker = setInterval(function () {
            if (timer === null) {
              refresh();
            }
          }, every * 1000);
        }
      };
      tick();
    }

    // In-place actions (D247, D250): a submit button, or a form, marked
    // `data-inline` posts its form in the background and swaps in the
    // answered page's copy of what the action changed, so the page
    // neither reloads nor jumps. What is swapped:
    // - the form's nearest `data-inline-region` (found in the answer by its
    //   id), and the regions `data-inline-also` names (ids, space-separated);
    // - else the page's live section; else the page simply reloads;
    // - with `data-inline="messages"`, only the messages: for a button that
    //   just queues something, the page itself staying as it is;
    // - and in every case the page's messages (`data-inline-messages`).
    // A swapped region keeps which of its `<details>` are open (by id, else
    // by place; the menu the action came from closes), the fields the user
    // changed but didn't send, the focus and the scroll position. A notice
    // that lands out of sight shows for a while in a corner as well. A
    // failed action shows its error; an answer without the region (a
    // sign-in page) reloads. Without script the form posts as usual.
    if (window.fetch && window.FormData && window.DOMParser && window.URLSearchParams) {
      const controls = "button, a[href], input, select, textarea, summary";
      // A field by its form's action and its name (and a box by its value).
      const fieldKey = function (field) {
        const box = field.type === "radio" || field.type === "checkbox";
        return (field.form ? field.form.getAttribute("action") : "") + "\n" + field.name +
          (box ? "\n" + field.value : "");
      };
      // How many fields under `root` go by each key: a field whose key
      // isn't its own can't be told from its twins after a swap, and is
      // left as the answer has it.
      const keyCounts = function (root) {
        const counts = new Map();
        root.querySelectorAll("select[name], textarea[name], input[name]").forEach(function (field) {
          const key = fieldKey(field);
          counts.set(key, (counts.get(key) || 0) + 1);
        });
        return counts;
      };
      // The fields under `root` the user changed, less those `skip` says
      // the server's answer is for.
      const changedFields = function (root, skip) {
        const kept = [];
        const counts = keyCounts(root);
        root.querySelectorAll("select[name], textarea[name], input[name]").forEach(function (field) {
          if (skip(field) || field.disabled || counts.get(fieldKey(field)) > 1) {
            return;
          }
          if (field.tagName === "SELECT") {
            if (field.multiple) {
              return;
            }
            const preset = Array.prototype.findIndex.call(field.options, function (option) {
              return option.defaultSelected;
            });
            if (field.selectedIndex !== Math.max(0, preset)) {
              kept.push({ key: fieldKey(field), value: field.value });
            }
          } else if (field.type === "checkbox" || field.type === "radio") {
            if (field.checked !== field.defaultChecked) {
              kept.push({ key: fieldKey(field), value: field.value, checked: field.checked });
            }
          } else if (["hidden", "submit", "button", "reset", "file", "image"].indexOf(field.type) < 0 &&
            field.value !== field.defaultValue) {
            kept.push({ key: fieldKey(field), value: field.value });
          }
        });
        return kept;
      };
      const restoreFields = function (root, kept) {
        if (kept.length === 0) {
          return;
        }
        const counts = keyCounts(root);
        const wanted = new Map(kept.map(function (pair) {
          return [pair.key, pair];
        }));
        root.querySelectorAll("select[name], textarea[name], input[name]").forEach(function (field) {
          const key = fieldKey(field);
          const pair = wanted.get(key);
          if (!pair || counts.get(key) > 1) {
            return;
          }
          if (field.type === "checkbox" || field.type === "radio") {
            field.checked = pair.checked;
          } else if (field.tagName === "SELECT") {
            if (Array.prototype.some.call(field.options, function (option) {
              return option.value === pair.value;
            })) {
              field.value = pair.value;
            }
          } else {
            field.value = pair.value;
          }
        });
      };
      const openStates = function (root) {
        const byId = new Map();
        const byPlace = [];
        root.querySelectorAll("details").forEach(function (details) {
          if (details.id) {
            byId.set(details.id, details.open);
          } else {
            byPlace.push(details.open);
          }
        });
        return { byId: byId, byPlace: byPlace };
      };
      const restoreOpen = function (root, states) {
        let place = 0;
        root.querySelectorAll("details").forEach(function (details) {
          if (details.id) {
            if (states.byId.has(details.id)) {
              details.open = states.byId.get(details.id);
            }
          } else {
            if (place < states.byPlace.length) {
              details.open = states.byPlace[place];
            }
            place += 1;
          }
        });
      };
      // A corner copy of the messages, for when the page's own are scrolled
      // out of sight; it goes after a few seconds. `quiet` when the page's
      // own copy is there for screen readers already.
      let toast = null;
      let toastTimer = null;
      const showToast = function (nodes, quiet) {
        if (toast !== null) {
          toast.remove();
          clearTimeout(toastTimer);
        }
        toast = document.createElement("div");
        toast.className = "inline-toast";
        if (quiet) {
          toast.setAttribute("aria-hidden", "true");
        }
        nodes.forEach(function (node) {
          const item = document.createElement("div");
          item.appendChild(node);
          toast.appendChild(item);
        });
        document.body.appendChild(toast);
        toastTimer = setTimeout(function () {
          if (toast !== null) {
            toast.remove();
            toast = null;
          }
        }, 6000);
      };
      const failure = function (text) {
        const alert = document.createElement("div");
        alert.className = "alert danger";
        alert.setAttribute("role", "alert");
        alert.textContent = text;
        return alert;
      };
      const busy = new Set();
      document.addEventListener("submit", function (event) {
        const form = event.target;
        const button = event.submitter || null;
        const marked = button && button.hasAttribute("data-inline")
          ? button
          : form.hasAttribute("data-inline") ? form : null;
        if (marked === null || event.defaultPrevented) {
          return;
        }
        const method = ((button && button.getAttribute("formmethod")) ||
          form.getAttribute("method") || "get").toLowerCase();
        if (method !== "post" || form.enctype === "multipart/form-data") {
          return;
        }
        const messagesOnly = marked.getAttribute("data-inline") === "messages";
        // The regions to swap, found in the answer by their ids (the live
        // section by its topic).
        const regions = [];
        if (!messagesOnly) {
          const nearest = (button || form).closest("[data-inline-region][id]");
          if (nearest) {
            regions.push(nearest);
          }
          (marked.getAttribute("data-inline-also") || "").split(/\s+/).forEach(function (id) {
            const also = id ? document.getElementById(id) : null;
            if (also && also.hasAttribute("data-inline-region") && regions.indexOf(also) < 0) {
              regions.push(also);
            }
          });
          if (regions.length === 0 && live) {
            regions.push(live);
          }
          if (regions.length === 0) {
            return;
          }
        }
        event.preventDefault();
        const keys = regions.length > 0 ? regions : [form];
        if (keys.some(function (key) {
          return busy.has(key);
        })) {
          return;
        }
        keys.forEach(function (key) {
          busy.add(key);
          key.setAttribute("aria-busy", "true");
        });
        // Which fields the answer is for, so they show what it says. In a
        // live section (Library Import, D247), whose one form holds every
        // row, an `action:id` button's row only; elsewhere the posted form.
        const acted = button && button.value.indexOf(":") > 0 ? button.value.split(":")[1] : null;
        const inLive = live !== null && regions.indexOf(live) >= 0;
        const skip = function (field) {
          if (inLive) {
            return acted !== null && field.name.endsWith("_" + acted);
          }
          return field.form === form;
        };
        const data = new FormData(form);
        if (button && button.name) {
          data.append(button.name, button.value);
        }
        const action = button && button.hasAttribute("formaction") ? button.formAction : form.action;
        fetch(action, {
          method: "POST",
          body: new URLSearchParams(data),
          credentials: "same-origin",
        })
          .then(function (response) {
            return response.text().then(function (html) {
              return { ok: response.ok, url: response.url, html: html };
            });
          })
          .then(function (answer) {
            const page = new DOMParser().parseFromString(answer.html, "text/html");
            const select = function (region) {
              return region === live
                ? page.querySelector('[data-live="' + live.dataset.live + '"]')
                : page.getElementById(region.id);
            };
            const nexts = regions.map(select);
            const messages = page.querySelector("[data-inline-messages]");
            const here = document.querySelector("[data-inline-messages]");
            if (!answer.ok && (nexts.indexOf(null) >= 0 || nexts.length === 0)) {
              // An error page: say so, and leave the page as it was.
              const said = page.querySelector(".alert.danger") || page.querySelector("main") || page.body;
              const text = (said ? said.textContent : answer.html).trim().slice(0, 300);
              const alert = failure(text || "The action failed; reload to try again");
              if (here) {
                here.replaceChildren(alert);
              }
              showToast([alert.cloneNode(true)], Boolean(here));
              return;
            }
            if (nexts.indexOf(null) >= 0 || (messagesOnly && !(here && messages))) {
              window.location.reload();
              return;
            }
            const anchor = regions.length > 0 ? regions[0] : (button || form);
            const before = anchor.getBoundingClientRect().top;
            // The browser's own scroll anchoring stands aside while the
            // page keeps the anchor in place itself.
            const root = document.documentElement;
            root.style.overflowAnchor = "none";
            requestAnimationFrame(function () {
              requestAnimationFrame(function () {
                root.style.overflowAnchor = "";
              });
            });
            const messagesInRegion = here !== null && regions.some(function (region) {
              return region.contains(here);
            });
            const focused = document.activeElement;
            let focusAt = null;
            regions.forEach(function (region, index) {
              const states = openStates(region);
              const kept = changedFields(region, skip);
              if (focused && region.contains(focused)) {
                focusAt = { region: region, place: Array.prototype.indexOf.call(region.querySelectorAll(controls), focused) };
              }
              const menu = form.closest("details");
              let menuPlace = -1;
              if (menu && region.contains(menu) && menu !== region && !menu.id) {
                menuPlace = Array.prototype.filter.call(region.querySelectorAll("details"), function (details) {
                  return !details.id;
                }).indexOf(menu);
              }
              region.innerHTML = nexts[index].innerHTML;
              if (menuPlace >= 0 && menuPlace < states.byPlace.length) {
                states.byPlace[menuPlace] = false;
              } else if (menu && menu.id && states.byId.has(menu.id) && menu !== region) {
                states.byId.set(menu.id, false);
              }
              restoreOpen(region, states);
              restoreFields(region, kept);
            });
            if (here && messages && !messagesInRegion) {
              here.innerHTML = messages.innerHTML;
            }
            // Keep what was acted on where it was on the screen.
            if (anchor.isConnected) {
              const moved = anchor.getBoundingClientRect().top - before;
              if (moved !== 0) {
                window.scrollBy(0, moved);
              }
            }
            if (focusAt !== null && focusAt.place >= 0) {
              const again = focusAt.region.querySelectorAll(controls)[focusAt.place];
              if (again) {
                again.focus({ preventScroll: true });
              }
            }
            const shown = document.querySelector("[data-inline-messages]");
            if (shown && shown.children.length > 0) {
              const box = shown.getBoundingClientRect();
              const header = document.querySelector(".page-header, header");
              const top = header ? header.getBoundingClientRect().bottom : 0;
              if (box.bottom <= top || box.top >= window.innerHeight) {
                showToast(Array.prototype.map.call(shown.children, function (child) {
                  return child.cloneNode(true);
                }), true);
              }
            }
            if (!messagesOnly && answer.url) {
              const url = new URL(answer.url);
              if (url.pathname === window.location.pathname) {
                url.hash = "";
                history.replaceState(null, "", url.pathname + url.search);
              }
            }
          })
          .catch(function () {
            window.location.reload();
          })
          .then(function () {
            keys.forEach(function (key) {
              busy.delete(key);
              key.removeAttribute("aria-busy");
            });
          });
      });
    }

    // The sidebar's running commands (D219): fetched again from
    // /system/activity when the queue changes, at most once a second:
    // every command's change of status announces it, housekeeping's too,
    // which the block leaves out, and the event doesn't say whose.
    // Without script they are as of page load.
    const activity = document.querySelector("[data-sidebar-activity]");
    if (activity) {
      let pending = null;
      let fetched = 0;
      const reload = function () {
        pending = null;
        fetched = Date.now();
        fetch(base + "/system/activity", { credentials: "same-origin" })
          .then(function (response) {
            return response.ok ? response.text() : null;
          })
          .then(function (html) {
            if (!html) {
              return;
            }
            const next = new DOMParser()
              .parseFromString(html, "text/html")
              .querySelector("[data-sidebar-activity]");
            if (next) {
              activity.innerHTML = next.innerHTML;
              activity.hidden = next.hidden;
            }
          })
          .catch(function () {});
      };
      listen(["commands", "all"], function () {
        if (pending === null) {
          pending = setTimeout(reload, Math.max(500, fetched + 1000 - Date.now()));
        }
      });
    }

    // The header search filters the series index (any view) as you type;
    // submitting still works without script.
    const search = document.querySelector(".series-search input");
    const list = document.querySelector("[data-series-list]");
    if (search && list) {
      search.addEventListener("input", function () {
        const term = search.value.trim().toLowerCase();
        for (const item of list.querySelectorAll("[data-title]")) {
          item.hidden = term !== "" && !item.dataset.title.includes(term);
        }
      });
    }

    // Interactive search (D220) and Cleanup (D223): the page opens at
    // once and its results area fetches what takes many seconds
    // (`?results=1`, `?list=1`); without script the area links to the
    // page with its results instead. The toolbar's count is the
    // fragment's `data-count`, else its rows.
    const searchResults = document.querySelector("[data-search-results]");
    if (searchResults) {
      const failed = function () {
        const alert = document.createElement("div");
        alert.className = "alert danger";
        alert.setAttribute("role", "alert");
        alert.textContent =
          searchResults.dataset.failed || "The search failed; reload to try again";
        searchResults.replaceChildren(alert);
        searchResults.removeAttribute("aria-busy");
      };
      fetch(searchResults.dataset.searchResults, { credentials: "same-origin" })
        .then(function (response) {
          // A redirect is the sign-in page, not results.
          return response.ok && !response.redirected ? response.text() : null;
        })
        .then(function (html) {
          if (html === null) {
            failed();
            return;
          }
          searchResults.innerHTML = html;
          searchResults.removeAttribute("aria-busy");
          const count = document.querySelector("[data-search-count]");
          if (count) {
            const counted = searchResults.querySelector("[data-count]");
            count.textContent = counted
              ? counted.dataset.count
              : String(searchResults.querySelectorAll("tbody tr").length);
            count.hidden = false;
          }
        })
        .catch(failed);
    }

    // Unsaved changes (D191; Sonarr #6102): an edit form (one with a
    // Save bar) that was changed asks before the page is left; saving
    // or submitting it doesn't.
    const unsaved = new Set();
    for (const form of document.querySelectorAll("form")) {
      if (form.method.toLowerCase() !== "post" || !form.querySelector(".form-actions")) {
        continue;
      }
      const mark = function () {
        unsaved.add(form);
      };
      form.addEventListener("input", mark);
      form.addEventListener("change", mark);
      form.addEventListener("submit", function () {
        unsaved.clear();
      });
    }
    window.addEventListener("beforeunload", function (event) {
      if (unsaved.size > 0) {
        event.preventDefault();
        event.returnValue = "";
      }
    });
  });
})();
