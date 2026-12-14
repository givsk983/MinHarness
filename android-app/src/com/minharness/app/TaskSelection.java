package com.minharness.app;

import java.util.LinkedHashMap;
import java.util.Map;
import java.util.concurrent.atomic.AtomicLong;

// UI-thread state. Only the snapshot ticket is issued on worker threads.
final class TaskSelection {
    final Map<String, String> tasks = new LinkedHashMap<>();
    private final AtomicLong revision = new AtomicLong();
    private final Map<String, String> terminal = new LinkedHashMap<>();
    private String preferred;
    private String ended;
    private boolean manual;

    long ticket() { return revision.incrementAndGet(); }

    static boolean valid(String id) {
        return id != null && !id.isEmpty() && id.equals(id.trim()) && !"null".equals(id);
    }

    String target() { return tasks.containsKey(preferred) ? preferred : null; }
    boolean accepts(String id) { return valid(id) && id.equals(target()); }

    void prefer(String id) {
        ticket();
        preferred = valid(id) ? id : null;
        manual = true;
    }

    void launched(String id) {
        prefer(id);
        ended = null;
        if (valid(id)) tasks.putIfAbsent(id, "");
    }

    void disconnect() {
        ticket();
        tasks.clear();
    }

    void finish(String id) {
        ticket();
        tasks.remove(id);
        if (id.equals(preferred)) {
            ended = id;
            preferred = null;
            manual = true;
        }
    }

    void starting(String id) {
        if (id.equals(ended)) ended = null;
    }

    boolean restore(long ticket, Map<String, String> snapshot) {
        if (ticket != revision.get()) return false;
        tasks.clear();
        if (ended != null && !snapshot.containsKey(ended)) ended = null;
        snapshot.forEach((id, name) -> {
            if (valid(id) && !id.equals(ended)) tasks.put(id, name);
        });
        if (preferred == null && !manual && tasks.size() == 1)
            preferred = tasks.keySet().iterator().next();
        return true;
    }

    String receipt(String sid, String id, String status) {
        if (!accepts(sid)) return null;
        if (!valid(id)) return status;
        String key = sid + "/" + id;
        if ("已排队".equals(status)) {
            if (terminal.containsKey(key)) return null;
        } else {
            terminal.put(key, status);
            if (terminal.size() > 128) terminal.remove(terminal.keySet().iterator().next());
        }
        return "插话" + status + " · " + id;
    }
}
