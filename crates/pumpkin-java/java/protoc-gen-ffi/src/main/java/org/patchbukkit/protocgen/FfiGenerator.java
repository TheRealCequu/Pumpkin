package org.patchbukkit.protocgen;

import com.google.protobuf.DescriptorProtos.FileDescriptorProto;
import com.google.protobuf.DescriptorProtos.MethodDescriptorProto;
import com.google.protobuf.DescriptorProtos.ServiceDescriptorProto;
import com.google.protobuf.compiler.PluginProtos.CodeGeneratorRequest;
import com.google.protobuf.compiler.PluginProtos.CodeGeneratorResponse;
import java.io.IOException;

/**
 * Protoc plugin that writes one class per service. Its methods call the function of the same name
 * in {@code src/calls/<area>.rs}.
 */
public final class FfiGenerator {

    private FfiGenerator() {}

    public static void main(String[] args) throws IOException {
        CodeGeneratorRequest request = CodeGeneratorRequest.parseFrom(System.in);
        CodeGeneratorResponse.Builder response = CodeGeneratorResponse.newBuilder()
            .setSupportedFeatures(CodeGeneratorResponse.Feature.FEATURE_PROTO3_OPTIONAL_VALUE);
        for (FileDescriptorProto file : request.getProtoFileList()) {
            if (!request.getFileToGenerateList().contains(file.getName())) continue;
            String javaPackage = file.getOptions().getJavaPackage();
            for (ServiceDescriptorProto service : file.getServiceList()) {
                response.addFile(CodeGeneratorResponse.File.newBuilder()
                    .setName(javaPackage.replace('.', '/') + "/" + service.getName() + ".java")
                    .setContent(generate(javaPackage, service)));
            }
        }
        response.build().writeTo(System.out);
    }

    private static String generate(String javaPackage, ServiceDescriptorProto service) {
        StringBuilder out = new StringBuilder("package " + javaPackage + ";\n\n"
            + "import org.patchbukkit.bridge.NativeCall;\n\n"
            + "public final class " + service.getName() + " {\n\n"
            + "    private static NativeCall[] calls = {};\n\n"
            + "    private " + service.getName() + "() {}\n\n"
            + "    /** Called by the server with the addresses of its functions. */\n"
            + "    public static void init(String names, long[] addresses) {\n"
            + "        calls = NativeCall.bind(\"" + service.getName() + "\", names, addresses");
        for (MethodDescriptorProto method : service.getMethodList()) {
            out.append(",\n            \"").append(method.getName()).append('"');
        }
        out.append(");\n    }\n");
        for (int i = 0; i < service.getMethodCount(); i++) {
            MethodDescriptorProto method = service.getMethod(i);
            String output = javaType(method.getOutputType());
            String name = Character.toLowerCase(method.getName().charAt(0)) + method.getName().substring(1);
            out.append("\n    public static ").append(output).append(' ').append(name)
                .append('(').append(javaType(method.getInputType())).append(" request) {\n")
                .append("        return NativeCall.get(calls, ").append(i).append(").invoke(request, ")
                .append(output).append(".parser());\n    }\n");
        }
        return out.append("}\n").toString();
    }

    /** Every message has a file of its own and its proto package as Java package. */
    private static String javaType(String protoType) {
        return protoType.startsWith(".google.protobuf.") ? "com" + protoType : protoType.substring(1);
    }
}
