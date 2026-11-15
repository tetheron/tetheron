// SPDX-License-Identifier: GPL-3.0-or-later
// Compile-time stubs for framework classes that are missing from android.jar and that the
// shell helper (org.tether.shell) must name in a method signature. `compileOnly` in :app, so
// nothing from here is packaged: at runtime the boot classpath provides the real classes.
plugins {
    `java-library`
}

java {
    sourceCompatibility = JavaVersion.VERSION_17
    targetCompatibility = JavaVersion.VERSION_17
}
