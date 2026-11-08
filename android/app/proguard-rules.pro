# SPDX-License-Identifier: GPL-3.0-or-later
# Wire-generated messages are accessed via their ADAPTER companions; keep them intact.
-keep class org.tether.proto.v1.** { *; }
-keep class com.squareup.wire.** { *; }
-dontwarn com.squareup.wire.**
-dontwarn okio.**
