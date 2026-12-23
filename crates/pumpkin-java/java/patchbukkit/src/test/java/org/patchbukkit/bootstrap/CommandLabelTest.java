package org.patchbukkit.bootstrap;

import static org.junit.jupiter.api.Assertions.assertEquals;
import static org.junit.jupiter.api.Assertions.assertFalse;
import static org.junit.jupiter.api.Assertions.assertTrue;

import java.io.PrintWriter;
import java.io.StringWriter;
import org.bukkit.command.CommandException;
import org.junit.jupiter.api.Test;

class CommandLabelTest {

    @Test
    void argumentsStayOutOfTheLog() {
        assertEquals("/login", CommandBridge.commandLabel("login secret"));
        assertEquals("/login", CommandBridge.commandLabel("  login\tsecret"));
        assertEquals("/login", CommandBridge.commandLabel("login\u00a0secret"));

        Throwable cause = new IllegalStateException("bad password secret");
        StringWriter log = new StringWriter();
        CommandBridge.redacted(new CommandException("Unhandled exception executing 'login secret'", cause))
            .printStackTrace(new PrintWriter(log));
        assertFalse(log.toString().contains("secret"), log.toString());
        assertTrue(log.toString().contains("java.lang.IllegalStateException"), log.toString());
        assertTrue(log.toString().contains("CommandLabelTest"), log.toString());
    }
}
