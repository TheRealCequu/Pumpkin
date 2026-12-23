plugins {
    java
    application
}

repositories {
    maven {
        name = "papermc"
        url = uri("https://repo.papermc.io/repository/maven-public/")
    }
    mavenCentral()
}

dependencies {
    implementation("com.google.protobuf:protobuf-java:4.36.2")
}

application {
    mainClass.set("org.patchbukkit.protocgen.FfiGenerator")
}

tasks.jar {
    manifest {
        attributes["Main-Class"] = "org.patchbukkit.protocgen.FfiGenerator"
    }
    from(configurations.runtimeClasspath.get().map { if (it.isDirectory) it else zipTree(it) })
    duplicatesStrategy = DuplicatesStrategy.EXCLUDE
}
