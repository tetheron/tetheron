# Mirror your phone screen

In this tutorial we show the phone's screen in a window on the desktop, click
and type in it, and close it again. On the way we set up the *enhanced tier*,
which is done once per phone.

We take one route: a USB cable. Setting up over Wi-Fi instead is covered in
[Set up the enhanced tier](../how-to/set-up-enhanced-tier.md).

You need:

- a phone that is paired and connected, as at the end of
  [Connect your phone for the first time](first-connection.md);
- a USB data cable between the phone and the desktop;
- about ten minutes.

The names of the phone's settings below are the ones on a Samsung phone. Other
phones name them slightly differently. This is also the only phone the steps
have been checked on (a Galaxy A55).

> [!IMPORTANT]
> The set-up gives the desktop a developer connection to the phone. Through
> it a computer can see the screen, type, install apps and change settings on
> the phone. Do this only on a computer you trust and keep to yourself.
> [About privilege tiers and adb](../explanation/privilege-tiers.md) explains
> what is granted and how to take it back.

## 1. Find the Phone screen row

1. Open **Tether** on the desktop and select your phone.
2. On the **Overview** tab, look for the group **Phone screen**.

We see a row titled **Not set up** with a **Set up** button.

![The device overview with the Phone screen group](../images/desktop/overview.png)

Leave the window open. The next two steps happen on the phone.

## 2. Turn on Developer options

1. On the phone, open **Settings → About phone → Software information**.
2. Tap **Build number** seven times.
3. Enter the phone's PIN when it asks.

Go back to the first page of Settings. We see a new entry,
**Developer options**.

![Placeholder: the Software information page with Build number](../images/android/developer-options.svg)

## 3. Turn on USB debugging

1. Open **Settings → Developer options**.
2. Switch **USB debugging** on and confirm the phone's question.

The switch stays on.

![Placeholder: the USB debugging switch in Developer options](../images/android/usb-debugging.svg)

## 4. Plug in the cable

Connect the phone to the desktop with the USB cable and unlock the phone.
Keep it unlocked for the next steps.

## 5. Start the set-up wizard

1. In Tether on the desktop, press **Set up** in the **Phone screen** group.

   A dialog titled **Phone screen** opens. Its first page is headed **See and
   control your phone from here** and lists **What you are allowing**.

   ![The first page of the set-up wizard](../images/desktop/enhanced-wizard.png)

2. Read the page, then press **Continue**.

   The page **On the phone** appears, headed **Get the phone ready**. Its
   numbered steps describe Wireless debugging, which we do not need with a
   cable.

3. Press **The phone is connected by USB**.

   The page **Connecting** appears and says **Connecting to the phone…**.

4. Look at the phone. It asks whether to allow USB debugging from this
   computer. Tick **Always allow from this computer** and allow it.

   On the desktop the text changes to **Starting the helper on the phone…**,
   and a few seconds later the wizard moves on.

   If the page shows a problem instead, for example
   **Waiting for permission on the phone**, check that the phone is unlocked,
   answer its question, and press **Try again**.

## 6. Skip the permissions for now

The wizard now shows the page **Permissions**, headed **Permissions for the
Tether app**. It lists permissions that the desktop can switch on for the
Tether app on the phone. None of them is needed to mirror the screen.

Press **Continue**.

We see the last page, **The phone screen is ready**.

## 7. Open the phone screen

Press **Open phone screen**.

The wizard closes and a new window opens with the phone's name as its title.
It says **Opening the phone screen…** and then shows the phone's screen. The
first picture can take a few seconds.

![The phone screen window](../images/desktop/mirror-window.png)

> [!NOTE]
> The window shows whatever is on the phone's screen, including notifications
> and messages. Screens that an app has protected, such as some banking apps,
> stay black.

## 8. Click and type

The mouse is your finger and the desktop keyboard types on the phone.

1. Click an app icon in the window. The app opens, on the phone and in the
   window.
2. Hold the left button and drag to swipe. Turn the wheel to scroll.
3. Click a text field, for example a search box, and type a few words on the
   desktop keyboard. The words appear in the field.
4. Click with the right mouse button. The phone goes back one step.
5. Press the middle one of the three buttons at the left of the window's
   header bar. Its tooltip starts with **Home**. The phone shows its home
   screen.

## 9. Close the window

Close the window with its close button.

The mirroring stops. In the main Tether window the **Phone screen** row now
reads **Phone screen is ready** with **Connected over USB.** underneath, and
its button is **Open**. Press it whenever you want the phone screen back; the
set-up does not have to be repeated.

## What we did

- We turned on Developer options and USB debugging on the phone.
- We let the desktop link to the phone through adb and start Tether's helper
  on it.
- We opened, used and closed the phone screen window.

## Where to go next

- [Mirror the screen and open phone apps](../how-to/mirror-screen-and-apps.md):
  keyboard shortcuts, the phone's screen off while mirroring, phone apps in
  their own windows, and the phone's audio on the desktop.
- [Set up the enhanced tier](../how-to/set-up-enhanced-tier.md): work without
  the cable, and apply the permissions we skipped.
- [About screen mirroring, app windows and the webcam](../explanation/screen-mirroring.md):
  how the picture gets from the phone to the window.
