# Java plugins

Runs plugins for Bukkit, Spigot, Paper and Folia. The server creates a Java virtual machine in its own process and starts
the real Paper in it, without worlds, players and connections of its own. Plugins talk to that Paper. The bridge changes
some of its methods (`java/patchbukkit/.../bootstrap/*Bridge.java`), so that they ask the server instead.

## Building

```sh
cd crates/pumpkin-java/java && ./gradlew :patchbukkit:jar   # needs Java 25
cargo build -p pumpkin
```

The jar becomes a part of the binary. Without it everything still compiles, and the server says that it has no Java plugin
support. `PHYNIX_JAVA_BRIDGE` names a jar in another place. A server that is started with it uses that jar instead of its
own, so a change of only the Java half needs no build of the server.

Paper itself is never a part of the binary or of this repository. The server downloads it and builds it in `cache/java/`.

## Threads

- **Server thread** (`host/server_thread.rs`): Paper's main thread. `ServerThread::run` gives it a job, waits for the end
  and lends it what the waiting thread is doing (`ThreadContext`), so a changed block belongs to the region whose event it
  is. `run_on_tick` is for work that belongs to no region, like a command of the console. On the Server thread itself both
  run at once: an event inside an event never waits.
- **Async pool** (`host/async_pool.rs`): events that are asynchronous on Paper. Events of the same kind keep their order
  for one player. Fired by a plugin on the Server thread, such an event stays there, so create it with
  `!Bukkit.isPrimaryThread()`: Paper refuses an asynchronous event on its main thread.
- Every server tick starts with one job for the schedulers (`calls/scheduler.rs`, `SchedulerBridge.tick`).

Never fire an event while you hold a lock, and never wait on the Server thread for something that needs a tick.

## A call from Java to the server

1. Declare it in the `.proto` of its area: `rpc GetThing(GetThingRequest) returns (GetThingResponse);`
2. Write `pub fn get_thing(request: GetThingRequest) -> CallResult<GetThingResponse>` in the file of the area in
   `src/calls/`, or take its name off the `not_connected!` list there. Get worlds, chunks, entities and players only from
   `host/access.rs`.
3. Java calls `<Area>Calls.getThing(...)`, which is generated. An error of the call becomes a `NativeCallException`.
   The first one of each name is logged.

Calls that plugins make thousands of times in a tick go through `calls/fast_path.rs` and `NativeFastPathFfi`.
Example: `get_block_state_id` and `WorldBridge.getBlockState`.

What Paper refuses on other threads must fail here too: call `AsyncCatcher.catchOp` first, as `WorldBridge.setBlock` does.

A call has to answer before it returns. For a method with a future, call it on a thread that may wait and complete the
future on the Server thread, as Paper does:
`CompletableFuture.supplyAsync(() -> <the call>, Util.ioPool()).thenAcceptAsync(future::complete, MinecraftServer.getServer())`.

## An event

1. Declare it in `events/*.proto` and in the `oneof` of `events/event.proto`.
2. Implement `JavaEvent` for the event of the server in the file of its area in `src/events/` and add its Bukkit class to
   `EVENTS` there. An event that nobody listens to costs nothing. A listener of `BlockExpEvent` also hears a
   `BlockBreakEvent`: `EventBridge` finds such subclasses in `EVENTS`, so each class that can be fired needs its own line.
3. Add a case to the class of its area in `java/.../events/`, which creates the Bukkit event and puts the changes of the
   plugins into the answer.

Examples: `BlockBreakEvent` on the Server thread, `AsyncPlayerPreLoginEvent` in the async pool.

If a plugin cancels an event and the rest of its answer can't be converted, the event still ends up cancelled.

Don't make up a value. If something is missing, extend the event of the server or let the call fail.
