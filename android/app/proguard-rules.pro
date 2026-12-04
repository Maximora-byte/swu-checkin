-keepattributes *Annotation*,Signature,InnerClasses,EnclosingMethod

# JNA native dispatch and UniFFI callback interfaces rely on reflection and native symbols.
-keep class com.sun.jna.** { *; }
-keepclassmembers class * extends com.sun.jna.** { *; }
-keepclassmembers class * implements com.sun.jna.Callback { *; }
-keep class * implements com.sun.jna.Library { *; }
-keep class * implements com.sun.jna.Callback { *; }
-dontwarn com.sun.jna.**
-dontwarn java.awt.**
-dontwarn java.beans.**

-keep class uniffi.** { *; }
-keepclassmembers class uniffi.** { *; }
-keep class io.github.maximorabyte.swucheckin.bindings.** { *; }
-keepclassmembers class io.github.maximorabyte.swucheckin.bindings.** { *; }
