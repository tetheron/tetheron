# Mirror your phone screen

In this tutorial we show the phone's screen in a window on the desktop, click
and type in it, and close it again. On the way we set up the enhanced tier,
which is done once per phone. We use a USB cable.

We start where
[Connect your phone for the first time](first-connection.md) ended: the phone
is paired and connected, and because we installed the Android app with adb,
Developer options and USB debugging are on and the phone already allows this
computer. If you installed the app another way, do the adb preparation in
[Install Tetheron on Android](../how-to/install-android.md) first.

You also need a USB data cable and about five minutes.

> [!IMPORTANT]
> The set-up lets the desktop see the phone's screen, type, install apps and
> change settings on the phone. Do this only on a computer you trust and keep
> to yourself.
> [About privilege tiers and adb](../explanation/privilege-tiers.md) explains
> what is granted and how to take it back.

## 1. Find the Phone screen row

1. Connect the phone to the desktop with the USB cable and unlock it. Keep it
   unlocked for the next steps.
2. Open **Tetheron** (**Tether** in 0.4.1 and earlier) on the desktop and
   select your phone.
3. On the **Overview** tab, look for the group **Phone screen**.

We see a row titled **Not set up** with a **Set up** button.

![The device overview with the Phone screen group](../images/desktop/overview.png)

## 2. Run the set-up wizard

1. Press **Set up**.

   A dialog titled **Phone screen** opens. Its first page is headed **See and
   control your phone from here** and lists **What you are allowing**.

   ![The first page of the set-up wizard](../images/desktop/enhanced-wizard.png)

2. Read the page, then press **Continue**.

   The page **On the phone** appears, headed **Get the phone ready**. Its
   numbered steps describe Wireless debugging, which we do not need with a
   cable.

3. Press **The phone is connected by USB**.

   The page **Connecting** appears and says **Connecting to the phone…**. The
   text changes to **Starting the helper on the phone…**, and a few seconds
   later the wizard moves on.

   If the page shows **Waiting for permission on the phone**, look at the
   phone. Tick **Always allow from this computer**, allow USB debugging, and
   press **Try again**.

4. The wizard now shows the page **Permissions**, headed **Permissions for
   the Tetheron app**. None of them is needed to mirror the screen. Press
   **Continue**.

We see the last page, **The phone screen is ready**.

## 3. Open the phone screen

Press **Open phone screen**.

The wizard closes and a new window opens with the phone's name as its title.
It says **Opening the phone screen…** and then shows the phone's screen. The
first picture can take a few seconds.

![The phone screen window](../images/desktop/mirror-window.png)

> [!NOTE]
> The window shows whatever is on the phone's screen, including notifications
> and messages. Screens that an app has protected, such as some banking apps,
> stay black.

## 4. Click and type

1. Click an app icon in the window. The app opens, on the phone and in the
   window.
2. Hold the left button and drag to swipe. Turn the wheel to scroll.
3. Click a text field, for example a search box, and type a few words on the
   desktop keyboard. The words appear in the field.
4. Click with the right mouse button. The phone goes back one step.
5. Press the middle one of the three buttons at the left of the window's
   header bar. Its tooltip starts with **Home**. The phone shows its home
   screen.

## 5. Close the window

Close the window with its close button.

The mirroring stops. In the main Tetheron window the **Phone screen** row now
reads **Phone screen is ready** with **Connected over USB.** underneath, and
its button is **Open**. Press it whenever you want the phone screen back. The
set-up does not have to be repeated.

## Where to go next

- [Mirror the screen and open phone apps](../how-to/mirror-screen-and-apps.md):
  keyboard shortcuts, phone apps in their own windows, and the phone's audio
  on the desktop.
- [Set up the enhanced tier](../how-to/set-up-enhanced-tier.md): work without
  the cable, and apply the permissions we skipped.
