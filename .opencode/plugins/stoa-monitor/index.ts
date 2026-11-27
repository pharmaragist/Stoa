import { execFile } from "node:child_process"
import { readFile, readdir } from "node:fs/promises"
import { resolve } from "node:path"
import { promisify } from "node:util"

import { Plugin } from "@opencode/plugin"

const execFileAsync = promisify(execFile)
const LOG_DIR = "/tmp/opencode"

type Mode = "start" | "stop" | "status" | "run"

interface StoaMonitorInput {
  mode?: Mode
  app?: string
  appArgs?: string[]
  socket?: string
  settle?: number
}

interface RunResult {
  code: number | null
  stdout: string
  stderr: string
}

interface PidState {
  file: string
  socket?: string
  runtimeDir?: string
  pid?: string
  start?: string
  kind: "kwin" | "dbus" | "app"
}

interface ProcessReport {
  file: string
  kind: string
  pid?: string
  state: "alive" | "zombie" | "stale" | "unknown" | "missing"
  expectedStart?: string
  actualStart?: string
}

function asText(value: unknown): string {
  return typeof value === "string" ? value : ""
}

function parsePidState(file: string, text: string): PidState[] {
  const values = new Map<string, string>()
  for (const line of text.split("\n")) {
    const index = line.indexOf("=")
    if (index <= 0) continue
    values.set(line.slice(0, index), line.slice(index + 1))
  }
  const entries: PidState[] = []
  const kinds: Array<[PidState["kind"], string, string]> = [
    ["kwin", "kwin_pid", "kwin_start"],
    ["dbus", "dbus_pid", "dbus_start"],
    ["app", "app_pid", "app_start"],
  ]
  for (const [kind, pidKey, startKey] of kinds) {
    const pid = values.get(pidKey)
    if (!pid) continue
    entries.push({
      file,
      kind,
      pid,
      start: values.get(startKey),
      socket: values.get("socket"),
      runtimeDir: values.get("runtime_dir"),
    })
  }
  return entries
}

async function readPidStates(): Promise<PidState[]> {
  let names: string[]
  try {
    names = await readdir(LOG_DIR)
  } catch {
    return []
  }
  const states: PidState[] = []
  for (const name of names) {
    if (!name.startsWith("stoa-monitor-") || !name.endsWith(".pid")) continue
    const file = resolve(LOG_DIR, name)
    try {
      states.push(...parsePidState(file, await readFile(file, "utf8")))
    } catch {
      // A state file can disappear while a stop is in progress.
    }
  }
  return states
}

async function procStat(pid: string): Promise<{ state: string; start: string } | undefined> {
  if (!/^\d+$/.test(pid)) return undefined
  try {
    const line = await readFile(`/proc/${pid}/stat`, "utf8")
    const close = line.lastIndexOf(") ")
    if (close < 0) return undefined
    const fields = line.slice(close + 2).trim().split(/\s+/)
    if (fields.length < 20) return undefined
    return { state: fields[0] ?? "", start: fields[19] ?? "" }
  } catch {
    return undefined
  }
}

async function inspectProcesses(): Promise<ProcessReport[]> {
  const states = await readPidStates()
  const reports: ProcessReport[] = []
  for (const state of states) {
    const actual = state.pid ? await procStat(state.pid) : undefined
    let report: ProcessReport["state"] = "unknown"
    if (!state.pid) {
      report = "missing"
    } else if (!actual) {
      report = "stale"
    } else if (actual.state === "Z") {
      report = "zombie"
    } else if (state.start && actual.start === state.start) {
      report = "alive"
    } else {
      report = "stale"
    }
    reports.push({
      file: state.file,
      kind: state.kind,
      pid: state.pid,
      state: report,
      expectedStart: state.start,
      actualStart: actual?.start,
    })
  }
  return reports
}

async function runScript(script: string, args: string[], signal?: AbortSignal): Promise<RunResult> {
  try {
    const { stdout, stderr } = await execFileAsync(script, args, {
      signal,
      timeout: 60_000,
      maxBuffer: 2 * 1024 * 1024,
    })
    return { code: 0, stdout, stderr }
  } catch (error) {
    const failure = error as NodeJS.ErrnoException & {
      stdout?: string
      stderr?: string
      code?: number | string
    }
    return {
      code: typeof failure.code === "number" ? failure.code : 1,
      stdout: failure.stdout ?? "",
      stderr: failure.stderr ?? String(error),
    }
  }
}

function formatResult(payload: unknown): { content: string } {
  return { content: JSON.stringify(payload, null, 2) }
}

function settleArg(value: unknown): string | undefined {
  const text = typeof value === "number" ? String(value) : asText(value)
  if (!text) return undefined
  const parsed = Number(text)
  if (!Number.isFinite(parsed) || parsed < 0 || parsed > 60) {
    throw new Error("settle must be a number from 0 to 60 seconds")
  }
  return text
}

function socketArg(value: unknown): string | undefined {
  const socket = asText(value)
  if (!socket) return undefined
  if (!/^[A-Za-z0-9._-]{1,80}$/.test(socket) || socket.startsWith(".")) {
    throw new Error("invalid socket name")
  }
  return socket
}

function appArgs(value: unknown): string[] {
  if (!Array.isArray(value)) return []
  return value.filter((item): item is string => typeof item === "string")
}

export default Plugin.define({
  id: "stoa.monitor",
  async setup(ctx) {
    const script = resolve(ctx.location.directory, "scripts/stoa-visual-monitor.sh")

    await ctx.tool.transform((editor) => {
      editor.namespace({
        name: "stoa",
        description: "Isolated Stoa visual-monitor tools",
      })

      editor.add({
        name: "monitor",
        description:
          "Create, stop, inspect, or run-and-clean an isolated Wayland visual monitor for Stoa. Never touches the user's desktop session.",
        input: {
          type: "object",
          properties: {
            mode: {
              type: "string",
              enum: ["start", "stop", "status", "run"],
              description:
                "start leaves an isolated compositor running; stop cleans recorded instances; status reports leftovers; run starts, captures, then always stops.",
            },
            app: {
              type: "string",
              description: "Optional executable to launch inside the isolated compositor.",
            },
            appArgs: {
              type: "array",
              items: { type: "string" },
              description: "Arguments for app. Use mode=start or mode=run.",
            },
            socket: {
              type: "string",
              description: "Optional unique socket name. Defaults to stoa-monitor-<uid>.",
            },
            settle: {
              type: "number",
              description: "Seconds to wait before the single screen-copy attempt; 0..60.",
            },
          },
          required: ["mode"],
          additionalProperties: false,
        },
        options: { namespace: "stoa", codemode: true },
        execute: async (rawInput, toolContext) => {
          const input = (rawInput ?? {}) as StoaMonitorInput
          const mode = input.mode ?? "status"
          if (!["start", "stop", "status", "run"].includes(mode)) {
            throw new Error(`unknown stoa monitor mode: ${mode}`)
          }

          const socket = socketArg(input.socket)
          const settle = settleArg(input.settle)
          const argsForStart: string[] = ["--start", "--yes"]
          if (socket) argsForStart.push("--socket", socket)
          if (settle) argsForStart.push("--settle", settle)

          const app = asText(input.app)
          if (app) {
            argsForStart.push("--app", app, ...appArgs(input.appArgs))
          }

          if (mode === "status") {
            const processes = await inspectProcesses()
            const clean = processes.every(
              (entry) => entry.state === "stale" || entry.state === "missing",
            )
            return formatResult({ mode, clean, processes })
          }

          const context = toolContext as unknown as {
            sessionID: string
            agent: string
            messageID: string
            id: string
            signal?: AbortSignal
            progress?: (update: { status: string }) => Promise<void> | void
          }

          await ctx.permission.assert({
            sessionID: context.sessionID,
            agent: context.agent,
            source: {
              type: "tool",
              messageID: context.messageID,
              id: context.id,
            },
            action: "stoa-monitor",
            resources: ["isolated-wayland", mode],
            save: ["isolated-wayland"],
          })

          if (context.progress) await context.progress({ status: `stoa monitor ${mode}` })

          if (mode === "start") {
            const start = await runScript(script, argsForStart, context.signal)
            const processes = await inspectProcesses()
            return formatResult({
              mode,
              start,
              processes,
              note: "Persistent monitor. Call mode=stop when finished; no dead processes are left by mode=run.",
            })
          }

          if (mode === "stop") {
            const args = ["--stop"]
            if (socket) args.push("--socket", socket)
            const stop = await runScript(script, args, context.signal)
            const processes = await inspectProcesses()
            const clean = processes.every(
              (entry) => entry.state === "stale" || entry.state === "missing",
            )
            return formatResult({ mode, stop, processes, clean })
          }

          let start: RunResult | undefined
          let stop: RunResult | undefined
          try {
            start = await runScript(script, argsForStart, context.signal)
          } finally {
            // Always clean up, even if start failed after spawning the compositor.
            stop = await runScript(script, ["--stop", ...(socket ? ["--socket", socket] : [])])
          }
          const processes = await inspectProcesses()
          const clean = processes.every(
            (entry) => entry.state === "stale" || entry.state === "missing",
          )
          return formatResult({ mode, start, stop, processes, clean })
        },
      })
    })
  },
})
