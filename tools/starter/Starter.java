import java.io.BufferedReader;
import java.io.File;
import java.io.FileInputStream;
import java.io.FileOutputStream;
import java.io.IOException;
import java.io.InputStream;
import java.io.InputStreamReader;
import java.nio.file.Files;
import java.nio.file.Paths;
import java.security.DigestOutputStream;
import java.security.GeneralSecurityException;
import java.security.MessageDigest;
import java.util.ArrayList;
import java.util.Arrays;
import java.util.List;
import java.util.Properties;

/**
 * Unpacks the server from this jar, starts it and waits for its end, so that hosting panels can run
 * it like any other server.jar.
 */
public final class Starter extends Thread {
    /** In MB. Without a heap that is filled in advance it is about 50. */
    private static final long MAX_MEMORY = 300;

    /** Guarded by the class. */
    private static Process server;

    public static void main(String[] args) throws Exception {
        String arch = System.getProperty("os.arch");
        if (!"Linux".equals(System.getProperty("os.name"))
                || !"amd64".equals(arch) && !"x86_64".equals(arch)) {
            fail("This jar only runs on 64-bit Linux with an x86 processor (x86_64), and this is "
                    + System.getProperty("os.name") + " on " + arch
                    + ". Use the Phynix executable for your system instead.");
        }
        if (!new File("/lib64/ld-linux-x86-64.so.2").exists()) {
            fail("This system has no glibc, the C library that the server needs. Alpine images"
                    + " don't have it, choose one based on Debian or Ubuntu.");
        }

        Properties build = new Properties();
        try (InputStream in = Starter.class.getResourceAsStream("build.properties")) {
            build.load(in);
        }

        Runtime.getRuntime().addShutdownHook(new Starter());

        File directory = new File(".phynix").getAbsoluteFile();
        File binary = unpack(directory, build);
        boolean temporary = binary == null;
        if (temporary) {
            File fallback = new File(System.getProperty("java.io.tmpdir"));
            say("Programs can't be executed in " + directory + ", its file system is probably"
                    + " mounted with \"noexec\". Trying " + fallback + " instead.");
            directory = Files.createTempDirectory("phynix").toFile();
            binary = unpack(directory, build);
            if (binary == null) {
                delete(directory);
                fail("Programs can't be executed in " + fallback + " either. Allow it in one of the"
                        + " two, or set another directory with -Djava.io.tmpdir=...");
            }
        }

        List<String> command = new ArrayList<>();
        command.add(binary.getPath());
        command.addAll(Arrays.asList(args));
        Properties properties = serverProperties();
        if (!hasOption(args, "-p", "--port")) {
            // Pterodactyl sets the variable, other panels write vanilla's file.
            String port = System.getenv("SERVER_PORT");
            if (port != null && !port.isEmpty()) {
                command.add("--port");
                command.add(port);
            } else {
                addProperty(command, "--port", properties, "server-port");
            }
        }
        if (!hasOption(args, "-h", "--host")) {
            addProperty(command, "--host", properties, "server-ip");
        }
        ProcessBuilder builder = new ProcessBuilder(command).inheritIO();
        // The server stops when this process is killed, instead of holding the port and the world.
        builder.environment().put("PHYNIX_STARTER", "1");
        // For Java plugins. The server looks for another one if this is too old.
        builder.environment().putIfAbsent("PHYNIX_JAVA_HOME", System.getProperty("java.home"));
        warnAboutMemory();
        try {
            synchronized (Starter.class) {
                server = builder.start();
            }
        } catch (IOException e) {
            fail("Could not start the server: " + e.getMessage());
        }
        if (temporary) {
            // It keeps running without its file, and nothing is left behind however it ends.
            delete(directory);
        }

        int code = waitForServer();
        if (code == 1) {
            explainOldGlibc(build.getProperty("glibc"));
        }
        exit(code);
    }

    /** The JVM runs this when it is told to stop: the server saves the world and ends first. */
    @Override
    public void run() {
        synchronized (Starter.class) {
            if (server == null) {
                exit(143);
            }
        }
        server.destroy();
        exit(waitForServer());
    }

    private static int waitForServer() {
        while (true) {
            try {
                return server.waitFor();
            } catch (InterruptedException ignored) {
                // Nothing interrupts this on purpose.
            }
        }
    }

    /** Returns the server's executable, or null if the file system does not allow to execute it. */
    private static File unpack(File directory, Properties build) throws IOException {
        String hash = build.getProperty("sha256");
        File binary = new File(directory, "phynix-" + hash.substring(0, 12));
        if (binary.length() == Long.parseLong(build.getProperty("size"))) {
            return makeExecutable(binary) ? binary : null;
        }

        File unfinished = null;
        try {
            Files.createDirectories(directory.toPath());
            deleteBuilds(directory);
            unfinished = File.createTempFile("phynix-", ".part", directory);
            if (!makeExecutable(unfinished)) {
                unfinished.delete();
                return null;
            }
            say("Unpacking the server to " + directory);
            MessageDigest digest = MessageDigest.getInstance("SHA-256");
            try (InputStream in = Starter.class.getResourceAsStream("phynix");
                    FileOutputStream file = new FileOutputStream(unfinished)) {
                DigestOutputStream out = new DigestOutputStream(file, digest);
                byte[] buffer = new byte[65536];
                int length;
                while ((length = in.read(buffer)) > 0) {
                    out.write(buffer, 0, length);
                }
                file.getFD().sync();
            }
            StringBuilder found = new StringBuilder();
            for (byte part : digest.digest()) {
                found.append(Character.forDigit(part >> 4 & 15, 16))
                        .append(Character.forDigit(part & 15, 16));
            }
            if (!hash.contentEquals(found)) {
                throw new IOException("the jar is damaged, upload it again");
            }
            if (!unfinished.renameTo(binary)) {
                throw new IOException("could not rename " + unfinished);
            }
        } catch (IOException | GeneralSecurityException e) {
            if (unfinished != null) {
                unfinished.delete();
            }
            fail("Could not unpack the server to " + directory + ": " + e.getMessage());
        }
        return binary;
    }

    /** Always checked: backups and file managers tend to lose the permission. */
    private static boolean makeExecutable(File file) {
        return file.canExecute() || file.setExecutable(true, false) && file.canExecute();
    }

    private static void deleteBuilds(File directory) {
        File[] files = directory.listFiles();
        if (files != null) {
            for (File file : files) {
                if (file.getName().startsWith("phynix-")) {
                    file.delete();
                }
            }
        }
    }

    private static void delete(File directory) {
        deleteBuilds(directory);
        directory.delete();
    }

    private static boolean hasOption(String[] args, String shortName, String name) {
        for (String arg : args) {
            if (arg.equals(shortName) || arg.equals(name) || arg.startsWith(name + "=")) {
                return true;
            }
        }
        return false;
    }

    private static Properties serverProperties() {
        Properties properties = new Properties();
        try (InputStream in = new FileInputStream("server.properties")) {
            properties.load(in);
        } catch (IOException | IllegalArgumentException e) {
            return new Properties();
        }
        return properties;
    }

    private static void addProperty(
            List<String> command, String option, Properties properties, String key) {
        String value = properties.getProperty(key, "").trim();
        if (!value.isEmpty()) {
            say("Using " + key + "=" + value + " from server.properties");
            command.add(option);
            command.add(value);
        }
    }

    /** With -XX:+AlwaysPreTouch this process occupies its whole heap, which only waits here. */
    private static void warnAboutMemory() {
        try {
            for (String line : Files.readAllLines(Paths.get("/proc/self/status"))) {
                if (line.startsWith("VmRSS:")) {
                    long used = Long.parseLong(line.replaceAll("[^0-9]", "")) / 1024;
                    if (used > MAX_MEMORY) {
                        say("Java occupies " + used + " MB that the server can't use. Remove"
                                + " -XX:+AlwaysPreTouch from the start command or use -Xms128M.");
                    }
                }
            }
        } catch (IOException | NumberFormatException ignored) {
            // Only a hint is lost.
        }
    }

    /** The dynamic linker refuses to start the server with exit code 1 and a cryptic message. */
    private static void explainOldGlibc(String needed) {
        try {
            Process getconf = new ProcessBuilder("getconf", "GNU_LIBC_VERSION").start();
            BufferedReader reader =
                    new BufferedReader(new InputStreamReader(getconf.getInputStream()));
            String version = reader.readLine();
            if (version != null && version.startsWith("glibc 2.")
                    && minor(version.substring(6)) < minor(needed)) {
                say("The server needs the C library glibc " + needed + " or newer, and this system"
                        + " has " + version.substring(6) + ". Choose a Docker image with a newer"
                        + " Java, for example Java 21 or 25.");
            }
        } catch (IOException | NumberFormatException ignored) {
            // The message of the linker has to do.
        }
    }

    private static int minor(String version) {
        return Integer.parseInt(version.substring(2));
    }

    private static void say(String message) {
        System.err.println("[Phynix] " + message);
    }

    private static void fail(String message) {
        say(message);
        exit(1);
    }

    /** Unlike System.exit this doesn't run the shutdown hook, and works inside of it. */
    private static void exit(int code) {
        Runtime.getRuntime().halt(code);
    }
}
