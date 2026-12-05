const element = (id) => document.getElementById(id);

window.connectElgatoStreamDeckSocket = (port, uuid, event, _info, actionInfo) => {
  const info = JSON.parse(actionInfo);
  const isRating = info.action.endsWith(".rate");
  element("rating").hidden = !isRating;
  element("sorting").hidden = isRating;
  const keys = isRating ? ["stars"] : ["destination", "label"];
  let settings = info.payload.settings ?? {};
  const socket = new WebSocket(`ws://127.0.0.1:${port}`);

  function load() {
    for (const key of keys) element(key).value = settings[key] ?? (key === "stars" ? "5" : "");
  }

  socket.addEventListener("open", () => {
    socket.send(JSON.stringify({ event, uuid }));
    socket.send(JSON.stringify({ event: "getSettings", context: uuid }));
  });
  socket.addEventListener("message", ({ data }) => {
    const message = JSON.parse(data);
    if (message.event !== "didReceiveSettings") return;
    settings = message.payload.settings;
    load();
  });
  for (const key of keys) {
    element(key).addEventListener("change", () => {
      settings = { ...settings, [key]: element(key).value };
      if (socket.readyState === WebSocket.OPEN) {
        socket.send(JSON.stringify({ event: "setSettings", context: uuid, payload: settings }));
      }
    });
  }
  load();
};
