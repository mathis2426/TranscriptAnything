// Rename and delete dialogs of a library item (Bibliothèque and the
// transcript view).

import { useEffect, useId, useState } from "react";
import { toast } from "sonner";
import {
  AlertDialog,
  AlertDialogAction,
  AlertDialogCancel,
  AlertDialogContent,
  AlertDialogDescription,
  AlertDialogFooter,
  AlertDialogHeader,
  AlertDialogTitle,
} from "@/components/ui/alert-dialog";
import { Button } from "@/components/ui/button";
import { Dialog, DialogClose, DialogContent, DialogFooter, DialogHeader, DialogTitle } from "@/components/ui/dialog";
import { Input, Label } from "@/components/ui/misc";
import { errorMessage, libraryApi } from "@/lib/libraryApi";
import { useT } from "@/lib/preferences";
import type { LibraryItem } from "@/types/library";

export function RenameDialog({
  item,
  onOpenChange,
  onRenamed,
}: {
  /** The item to rename; `null` closes the dialog. */
  item: Pick<LibraryItem, "id" | "title"> | null;
  onOpenChange(open: boolean): void;
  onRenamed?(item: LibraryItem): void;
}) {
  const t = useT();
  const id = useId();
  const [title, setTitle] = useState("");
  const [busy, setBusy] = useState(false);
  useEffect(() => {
    if (item) setTitle(item.title);
  }, [item]);

  const submit = async (e: React.FormEvent) => {
    e.preventDefault();
    if (!item || !title.trim()) return;
    setBusy(true);
    try {
      const renamed = await libraryApi.rename(item.id, title);
      toast.success(t("lib.renamed"));
      onRenamed?.(renamed);
      onOpenChange(false);
    } catch (err) {
      toast.error(errorMessage(err));
    } finally {
      setBusy(false);
    }
  };

  return (
    <Dialog open={item !== null} onOpenChange={onOpenChange}>
      <DialogContent aria-describedby={undefined}>
        <form onSubmit={submit} className="flex flex-col gap-5">
          <DialogHeader>
            <DialogTitle>{t("lib.renameTitle")}</DialogTitle>
          </DialogHeader>
          <div className="flex flex-col gap-2">
            <Label htmlFor={`${id}-title`}>{t("lib.renameLabel")}</Label>
            <Input
              id={`${id}-title`}
              value={title}
              onChange={(e) => setTitle(e.target.value)}
              maxLength={200}
              autoFocus
              onFocus={(e) => e.currentTarget.select()}
            />
          </div>
          <DialogFooter>
            <DialogClose asChild>
              <Button type="button" variant="outline">
                {t("lib.cancel")}
              </Button>
            </DialogClose>
            <Button type="submit" disabled={busy || !title.trim() || title.trim() === item?.title}>
              {t("lib.renameConfirm")}
            </Button>
          </DialogFooter>
        </form>
      </DialogContent>
    </Dialog>
  );
}

export function DeleteDialog({
  item,
  onOpenChange,
  onDeleted,
}: {
  item: Pick<LibraryItem, "id" | "title"> | null;
  onOpenChange(open: boolean): void;
  onDeleted?(id: string): void;
}) {
  const t = useT();
  const [busy, setBusy] = useState(false);
  const confirm = async (e: React.MouseEvent) => {
    // Keep the dialog open until the deletion is done.
    e.preventDefault();
    if (!item) return;
    setBusy(true);
    try {
      await libraryApi.remove(item.id);
      toast.success(t("lib.deleted"));
      onOpenChange(false);
      onDeleted?.(item.id);
    } catch (err) {
      toast.error(errorMessage(err));
    } finally {
      setBusy(false);
    }
  };
  return (
    <AlertDialog open={item !== null} onOpenChange={onOpenChange}>
      <AlertDialogContent>
        <AlertDialogHeader>
          <AlertDialogTitle>{t("lib.deleteTitle", { title: item?.title ?? "" })}</AlertDialogTitle>
          <AlertDialogDescription>{t("lib.deleteBody")}</AlertDialogDescription>
        </AlertDialogHeader>
        <AlertDialogFooter>
          <AlertDialogCancel>{t("lib.cancel")}</AlertDialogCancel>
          <AlertDialogAction variant="destructive" onClick={confirm} disabled={busy}>
            {t("lib.deleteConfirm")}
          </AlertDialogAction>
        </AlertDialogFooter>
      </AlertDialogContent>
    </AlertDialog>
  );
}
