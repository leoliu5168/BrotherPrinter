# Rust finds this class by its name; Tauri finds the commands and callbacks by their annotations.
-keep public class tw.swiftprint.device.DevicePlugin {
  public <init>(...);
  @app.tauri.annotation.* <methods>;
}
-keep public class tw.swiftprint.device.WatchArgs { *; }
-keep class tw.swiftprint.device.Bridge {
  public static void tell(java.lang.String, java.lang.String);
}
-keep class tw.swiftprint.device.Native {
  native <methods>;
}
-keepattributes RuntimeVisibleAnnotations,AnnotationDefault
