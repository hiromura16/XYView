import { join } from "node:path";
import streamDeck, { SingletonAction } from "@elgato/streamdeck";

import { commandFor, exchange, findEndpoint } from "./client.mjs";

const prefix = "io.github.hiromura16.xyview";
const localData = process.env.LOCALAPPDATA;
const actions = ["previous", "next", "start_slideshow", "stop_slideshow", "rate", "sort", "delete"];

let pending = Promise.resolve();
let queued = 0;

class XYViewAction extends SingletonAction {
  constructor(command) {
    super();
    this.command = command;
    this.manifestId = `${prefix}.${command.replaceAll("_", "-")}`;
  }

  async onKeyDown({ action, payload }) {
    // Keep different keys in hardware event order. Never retry a file operation.
    if (queued >= 12) {
      await action.showAlert();
      return;
    }
    queued += 1;
    const executeUntil = Date.now() + 2000;
    const operation = pending.then(async () => {
      if (Date.now() > executeUntil) throw new Error("操作の有効時間が過ぎました。");
      if (!localData) throw new Error("LOCALAPPDATAが見つかりません。");
      const endpoint = await findEndpoint(join(localData, "XYView", "stream-deck"));
      await exchange(endpoint, commandFor(this.command, payload.settings));
    });
    pending = operation.catch(() => {}).finally(() => { queued -= 1; });
    try {
      await operation;
      if (["rate", "sort", "delete"].includes(this.command)) await action.showOk();
    } catch (error) {
      streamDeck.logger.warn(`${this.command}: ${error.message}`);
      await action.showAlert();
    }
  }

  onWillAppear(event) {
    return this.updateTitle(event);
  }

  onDidReceiveSettings(event) {
    return this.updateTitle(event);
  }

  async updateTitle({ action, payload }) {
    if (this.command === "rate") {
      const { stars } = commandFor("rate", payload.settings);
      await action.setTitle(stars ? `★${stars}` : "評価解除");
    } else if (this.command === "sort") {
      await action.setTitle(String(payload.settings.label ?? "").trim().slice(0, 16) || "仕分け");
    }
  }
}

for (const action of actions) streamDeck.actions.registerAction(new XYViewAction(action));
await streamDeck.connect();
