# SPDX-License-Identifier: GPL-3.0-or-later
# Wire-generated messages are accessed via their ADAPTER companions; keep them intact.
-keep class org.tether.proto.v1.** { *; }
-keep class com.squareup.wire.** { *; }
-dontwarn com.squareup.wire.**
-dontwarn okio.**

# Shell helper (ADR-0017): started by app_process by class name, never referenced from the
# app. Keep everything, with names: Main/CleanUp entry points, and the ContentResolver
# subclass whose methods override hidden framework methods by name and signature only.
-keep class org.tether.shell.** { *; }
# Hidden framework type named in those signatures; compile-time stub only (:hidden-api).
-dontwarn android.content.IContentProvider
# The helper reads the version it was loaded from.
-keep class org.tether.android.BuildConfig { *; }
