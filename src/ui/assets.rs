//! The kit's component icons, plus the few Lucide icons the app adds.

use std::borrow::Cow;

use gpui::{AssetSource, SharedString};
use gpui_kit::assets::{Assets, icon_assets};

icon_assets!(
    AppIcons,
    [
        ArrowLeftRight,
        CalendarCheck,
        CalendarDays,
        CalendarRange,
        CalendarX,
        ChartColumn,
        ChevronsLeftRight,
        CircleArrowUp,
        CirclePlus,
        CircleQuestionMark,
        Clock,
        CloudOff,
        CopyPlus,
        Download,
        Eye,
        Hourglass,
        KeyRound,
        Keyboard,
        Link,
        List,
        ListChecks,
        LogIn,
        MessageSquareText,
        MousePointerClick,
        PanelsTopLeft,
        PartyPopper,
        Rocket,
        SearchX,
        SquarePen,
        Trash,
        TreePalm,
        Unlink,
        UserRoundCog,
        UserX,
        Users
    ]
);

pub struct AppAssets;

impl AssetSource for AppAssets {
    fn load(&self, path: &str) -> gpui::Result<Option<Cow<'static, [u8]>>> {
        if let Some(bytes) = AppIcons.load(path)? {
            return Ok(Some(bytes));
        }
        Assets.load(path)
    }

    fn list(&self, path: &str) -> gpui::Result<Vec<SharedString>> {
        let mut paths = Assets.list(path)?;
        paths.extend(AppIcons.list(path)?);
        paths.sort();
        paths.dedup();
        Ok(paths)
    }
}
