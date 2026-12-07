# Web pages talk to the app through @JavascriptInterface methods (sign-in pages).
-keepclassmembers class * {
    @android.webkit.JavascriptInterface <methods>;
}

# Rust core (UniFFI over JNA): JNA reads these classes and fields by reflection.
-keep class com.sun.jna.** { *; }
-keep class * extends com.sun.jna.** { *; }
-keep class app.omnichat.rs.** { *; }
-dontwarn java.awt.**

# R8 miscompiles the chat screen's content (one very large function with dozens of captured
# states): Android refused its class at start ("VerifyError ... register v8 has type Undefined").
# Its methods are kept as Kotlin compiled them; they are still renamed and shrunk.
-keep,allowobfuscation,allowshrinking class app.omnichat.ui.ChatScreenKt { *; }
