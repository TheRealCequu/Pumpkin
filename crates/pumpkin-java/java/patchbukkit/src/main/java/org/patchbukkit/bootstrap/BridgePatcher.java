package org.patchbukkit.bootstrap;

import java.lang.reflect.Field;
import java.util.ArrayList;
import java.util.HashSet;
import java.util.LinkedHashMap;
import java.util.List;
import java.util.Map;
import java.util.Set;
import java.util.TreeSet;
import java.util.function.UnaryOperator;
import net.bytebuddy.ByteBuddy;
import net.bytebuddy.agent.ByteBuddyAgent;
import net.bytebuddy.asm.AsmVisitorWrapper;
import net.bytebuddy.description.method.MethodDescription;
import net.bytebuddy.description.type.TypeDescription;
import net.bytebuddy.dynamic.DynamicType;
import net.bytebuddy.dynamic.loading.ClassReloadingStrategy;
import net.bytebuddy.matcher.ElementMatcher;
import net.bytebuddy.matcher.ElementMatchers;
import net.bytebuddy.matcher.LatentMatcher;
import net.bytebuddy.matcher.NameMatcher;
import net.bytebuddy.matcher.StringSetMatcher;

/**
 * Puts the hooks of all bridges into Paper's classes. A class can only be redefined once, because
 * the next time would start from its original code again, so everything is collected first.
 */
public final class BridgePatcher {

    private record Hooks(String source, UnaryOperator<DynamicType.Builder<?>> transform) {}

    private static final Map<Class<?>, List<Hooks>> PENDING = new LinkedHashMap<>();

    private BridgePatcher() {}

    public static synchronized void register(
        Class<?> target,
        String source,
        UnaryOperator<DynamicType.Builder<?>> transform
    ) {
        PENDING.computeIfAbsent(target, key -> new ArrayList<>()).add(new Hooks(source, transform));
    }

    /** For classes that are not public. */
    public static void registerByName(String target, String source, UnaryOperator<DynamicType.Builder<?>> transform) {
        try {
            register(Class.forName(target, false, BridgePatcher.class.getClassLoader()), source, transform);
        } catch (ClassNotFoundException e) {
            throw new IllegalStateException(source + " hooks a class that Paper does not have: " + target, e);
        }
    }

    /** @throws IllegalStateException if a hook does not hit any method, because it would do nothing without a word */
    public static synchronized void applyAll() {
        ByteBuddyAgent.install();
        ByteBuddy byteBuddy = new ByteBuddy();
        List<String> misses = new ArrayList<>();
        // Several classes may share a list, and each has only some of its methods.
        Map<String, Set<String>> lists = new LinkedHashMap<>();
        for (Map.Entry<Class<?>, List<Hooks>> entry : PENDING.entrySet()) {
            Class<?> target = entry.getKey();
            DynamicType.Builder<?> builder = byteBuddy.redefine(target);
            for (Hooks hooks : entry.getValue()) {
                builder = hooks.transform().apply(builder);
                for (var matcher : matchers(target, hooks.transform().apply(byteBuddy.redefine(target)))) {
                    if (!hits(target, matcher)) misses.add(hooks.source() + ": no method of " + target.getName() + " fits " + matcher);
                    for (Set<String> names : names(matcher)) {
                        lists.computeIfAbsent(hooks.source() + ": " + names, key -> new HashSet<>(names))
                            .removeIf(name -> hits(target, ElementMatchers.named(name)));
                    }
                }
            }
            builder.make().load(target.getClassLoader(), ClassReloadingStrategy.fromInstalledAgent());
        }
        PENDING.clear();
        lists.forEach((list, unused) -> {
            if (!unused.isEmpty()) misses.add(list + " has names of no method: " + unused);
        });
        if (!misses.isEmpty()) {
            throw new IllegalStateException("Hooks that do not fit this version of Paper:\n" + String.join("\n", misses));
        }
    }

    private static List<ElementMatcher<? super MethodDescription>> matchers(Class<?> target, DynamicType.Builder<?> unfinished) {
        // Some steps of a builder only delegate to the one that collects everything. A visit leads to it.
        Object builder = unfinished.visit(AsmVisitorWrapper.NoOp.INSTANCE);
        List<Object> found = new ArrayList<>();
        collect(field(builder, "asmVisitorWrapper"), found);
        for (Object entry : (List<?>) field(field(builder, "methodRegistry"), "entries")) {
            found.add(field(entry, "matcher"));
        }
        return found.stream().<ElementMatcher<? super MethodDescription>>map(matcher -> resolve(target, matcher)).toList();
    }

    @SuppressWarnings("unchecked")
    private static ElementMatcher<? super MethodDescription> resolve(Class<?> target, Object matcher) {
        return matcher instanceof LatentMatcher<?> latent
            ? ((LatentMatcher<MethodDescription>) latent).resolve(TypeDescription.ForLoadedType.of(target))
            : (ElementMatcher<? super MethodDescription>) matcher;
    }

    private static void collect(Object wrapper, List<Object> matchers) {
        if (wrapper instanceof AsmVisitorWrapper.Compound) {
            for (Object part : (List<?>) field(wrapper, "asmVisitorWrappers")) {
                collect(part, matchers);
            }
        } else if (wrapper instanceof AsmVisitorWrapper.ForDeclaredMethods) {
            for (Object entry : (List<?>) field(wrapper, "entries")) {
                matchers.add(field(entry, "matcher"));
            }
        }
    }

    private static boolean hits(Class<?> target, ElementMatcher<? super MethodDescription> matcher) {
        return TypeDescription.ForLoadedType.of(target).getDeclaredMethods().stream().anyMatch(matcher::matches);
    }

    /** The lists of names. A wrong one would not be noticed next to those that fit. */
    @SuppressWarnings("unchecked")
    private static List<Set<String>> names(Object matcher) {
        if (matcher instanceof NameMatcher<?>) return names(field(matcher, "matcher"));
        if (matcher instanceof StringSetMatcher) return List.of(new TreeSet<>((Set<String>) field(matcher, "values")));
        if (matcher instanceof ElementMatcher.Junction.Conjunction<?> || matcher instanceof ElementMatcher.Junction.Disjunction<?>) {
            return ((List<?>) field(matcher, "matchers")).stream().flatMap(part -> names(part).stream()).toList();
        }
        return List.of();
    }

    /** Byte Buddy does not tell what a builder will do. Its version is fixed, it is a part of our jar. */
    private static Object field(Object object, String name) {
        for (Class<?> type = object.getClass(); type != null; type = type.getSuperclass()) {
            try {
                Field field = type.getDeclaredField(name);
                field.setAccessible(true);
                return field.get(object);
            } catch (NoSuchFieldException e) {
                // It is in a class above.
            } catch (IllegalAccessException e) {
                throw new IllegalStateException(e);
            }
        }
        throw new IllegalStateException(object.getClass() + " has no field " + name);
    }
}
