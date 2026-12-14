package com.minharness.app;

import java.util.Map;

// javac --release 11 -d <out> src/com/minharness/app/TaskSelection.java tests/TaskSelectionTest.java
// java -ea -cp <out> com.minharness.app.TaskSelectionTest
public final class TaskSelectionTest {
    public static void main(String[] args) {
        if (!TaskSelectionTest.class.desiredAssertionStatus()) throw new AssertionError("use -ea");
        Map<String,String> both = Map.of("a", "first", "b", "second");
        TaskSelection state = new TaskSelection();
        assert state.restore(state.ticket(), both);
        assert state.target() == null;
        state.prefer("b");
        assert state.accepts("b") && !state.accepts("a") && !state.accepts("");
        state.disconnect();
        assert !state.accepts("b");
        assert state.restore(state.ticket(), both) && state.accepts("b");
        long prior = state.ticket();
        state.prefer("a");
        assert !state.restore(prior, Map.of("b", "second")) && state.accepts("a");
        assert state.receipt("b", "1", "已排队") == null;
        assert state.receipt("a", "1", "未送达").contains("未送达");
        assert state.receipt("a", "1", "已排队") == null;
        assert state.receipt("a", "2", "已排队").contains("已排队");
        assert state.receipt("a", "2", "已应用").contains("已应用");
        state.finish("b");
        assert state.accepts("a");
        state.finish("a");
        assert state.target() == null;
        assert state.restore(state.ticket(), both) && state.target() == null;
        assert state.restore(state.ticket(), Map.of("b", "second")) && state.target() == null;
        state.prefer("history");
        assert state.restore(state.ticket(), both) && state.target() == null;
        state.launched("new");
        assert state.accepts("new") && !state.accepts("a");
        TaskSelection fresh = new TaskSelection();
        assert fresh.restore(fresh.ticket(), Map.of("a", "first")) && fresh.accepts("a");
        assert fresh.restore(fresh.ticket(), both) && fresh.accepts("a");
        assert !TaskSelection.valid(null) && !TaskSelection.valid("null") && !TaskSelection.valid(" ");
        System.out.println("TaskSelection PASS");
    }
}
