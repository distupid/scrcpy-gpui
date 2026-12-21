package android.app;
/** Compile-time stub only: the real hidden framework class is
 *  provided by the device at runtime via app_process and is
 *  never packaged into the dex. */
public class TaskStackListener {
    public void onTaskStackChanged() {}
    public void onTaskMovedToFront(ActivityManager.RunningTaskInfo taskInfo) {}
    public void onTaskDisplayChanged(int taskId, int newDisplayId) {}
}
