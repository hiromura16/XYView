import { readFile, readdir } from "node:fs/promises";
import { createConnection } from "node:net";
import { join } from "node:path";

const timeout = 3000;
const endpointName = /^instance-([1-9]\d{0,9})\.json$/;

function isRunning(pid) {
  try {
    process.kill(pid, 0);
    return true;
  } catch (error) {
    return error.code !== "ESRCH";
  }
}

export async function findEndpoint(directory) {
  const names = await readdir(directory).catch((error) => {
    if (error.code === "ENOENT") return [];
    throw error;
  });
  const candidates = names.flatMap((name) => {
    const match = endpointName.exec(name);
    return match && isRunning(Number(match[1])) ? [name] : [];
  });
  if (candidates.length > 1) {
    throw new Error("連携をオンにしたXYViewが複数あります。操作するウィンドウだけ連携をオンにしてください。");
  }
  if (!candidates.length) throw new Error("XYViewを開き、機能設定のStream Deck連携をオンにしてください。");

  const endpoint = JSON.parse(await readFile(join(directory, candidates[0]), "utf8"));
  if (endpoint.version !== 1 || !Number.isInteger(endpoint.port) ||
      endpoint.port < 1024 || endpoint.port > 65535 ||
      typeof endpoint.token !== "string" || !/^[a-f0-9]{64}$/.test(endpoint.token)) {
    throw new Error("XYViewの接続情報を認識できません。");
  }
  return endpoint;
}

export function exchange(endpoint, command) {
  return new Promise((resolve, reject) => {
    const socket = createConnection({ host: "127.0.0.1", port: endpoint.port });
    const timer = setTimeout(() => {
      socket.destroy(new Error("XYViewから応答がありません。"));
    }, timeout);
    let response = "";

    socket.setEncoding("utf8");
    socket.once("error", reject);
    socket.once("close", () => {
      clearTimeout(timer);
      reject(new Error("XYViewとの接続が閉じました。"));
    });
    socket.once("connect", () => {
      socket.write(JSON.stringify({ ...command, token: endpoint.token }) + "\n");
    });
    socket.on("data", (part) => {
      response += part;
      if (response.length > 4096) {
        socket.destroy(new Error("XYViewの応答が長すぎます。"));
        return;
      }
      const end = response.indexOf("\n");
      if (end < 0) return;
      try {
        const reply = JSON.parse(response.slice(0, end));
        if (reply.ok === true) resolve(reply);
        else reject(new Error(reply.message || "XYViewで操作を実行できませんでした。"));
      } catch (error) {
        reject(error);
      } finally {
        socket.destroy();
      }
    });
  });
}

export function commandFor(action, settings = {}) {
  switch (action) {
    case "rate": {
      const value = settings.stars ?? "5";
      if (!/^[0-5]$/.test(String(value))) throw new Error("評価は0〜5です。");
      return { action, stars: Number(value) };
    }
    case "sort":
      return { action, destination: String(settings.destination ?? "").trim() || null };
    default:
      return { action };
  }
}
