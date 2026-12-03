package id.ruangsehat.keycloak.waotp;

import java.lang.reflect.InvocationHandler;
import java.lang.reflect.Method;
import java.lang.reflect.Proxy;
import java.util.ArrayList;
import java.util.HashMap;
import java.util.List;
import java.util.Map;
import java.util.function.Function;
import java.util.stream.Stream;
import org.keycloak.authentication.AuthenticationFlowContext;
import org.keycloak.models.UserModel;

/**
 * Tiruan antarmuka Keycloak untuk test unit kelas autentikator (tanpa pustaka mock): proxy JDK yang mencatat setiap
 * panggilan. Metode berpenangan memakai penangannya; selebihnya mengembalikan proxy itu sendiri untuk metode berantai
 * (mis. LoginFormsProvider), tiruan longgar untuk antarmuka lain, aliran kosong, nol, atau null.
 */
final class Fakes {
    private Fakes() {}

    static final class Rec implements InvocationHandler {
        final List<String> calls = new ArrayList<>();
        final List<Object[]> args = new ArrayList<>();
        final Map<String, Function<Object[], Object>> handlers = new HashMap<>();
        private final Map<String, Object> nested = new HashMap<>();

        Rec on(String method, Function<Object[], Object> h) {
            handlers.put(method, h);
            return this;
        }

        boolean called(String method) {
            return calls.contains(method);
        }

        /** Argumen panggilan terakhir metode itu, atau null. */
        Object[] last(String method) {
            for (int i = calls.size() - 1; i >= 0; i--) {
                if (calls.get(i).equals(method)) {
                    return args.get(i);
                }
            }
            return null;
        }

        @Override
        public Object invoke(Object proxy, Method m, Object[] a) {
            if (m.getDeclaringClass() == Object.class) {
                return switch (m.getName()) {
                    case "equals" -> proxy == a[0];
                    case "hashCode" -> System.identityHashCode(proxy);
                    default -> "fake";
                };
            }
            Object[] args0 = a == null ? new Object[0] : a;
            calls.add(m.getName());
            args.add(args0);
            Function<Object[], Object> h = handlers.get(m.getName());
            if (h != null) {
                return h.apply(args0);
            }
            Class<?> t = m.getReturnType();
            if (t == void.class) {
                return null;
            }
            if (t == boolean.class) {
                return false;
            }
            if (t == int.class) {
                return 0;
            }
            if (t == long.class) {
                return 0L;
            }
            if (Stream.class.isAssignableFrom(t)) {
                return Stream.empty();
            }
            if (t != Object.class && t.isInstance(proxy)) {
                return proxy;
            }
            if (t.isInterface()) {
                return nested.computeIfAbsent(m.getName(), k -> fake(t, new Rec()));
            }
            return null;
        }
    }

    static <T> T fake(Class<T> type, Rec rec) {
        return type.cast(Proxy.newProxyInstance(Fakes.class.getClassLoader(), new Class<?>[] {type}, rec));
    }

    /** Pengguna dengan atribut tetap. */
    static UserModel user(String id, Map<String, String> attrs) {
        return fake(UserModel.class, new Rec().on("getId", a -> id).on("getFirstAttribute", a -> attrs.get((String) a[0])));
    }

    /** Pencatat event; tiap galat dicatat sebagai "error|detailKey=detailValue". */
    static final class Events implements AuthEvents {
        final List<String> errors = new ArrayList<>();
        final List<String> copies = new ArrayList<>();
        final List<UserModel> users = new ArrayList<>();
        /** Urutan panggilan: "remove:<kunci>" dan "error:<galat>". */
        final List<String> order = new ArrayList<>();

        @Override
        public void removeDetail(AuthenticationFlowContext ctx, String key) {
            order.add("remove:" + key);
        }

        @Override
        public void error(AuthenticationFlowContext ctx, UserModel user, String key, String value, String error) {
            users.add(user);
            order.add("error:" + error);
            errors.add(error + (key == null ? "" : "|" + key + "=" + value));
        }

        @Override
        public void errorCopy(AuthenticationFlowContext ctx, UserModel user, String key, String value, String error) {
            users.add(user);
            copies.add(error + (key == null ? "" : "|" + key + "=" + value));
        }
    }
}
