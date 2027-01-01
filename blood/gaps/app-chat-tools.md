# Tool cards, pictures and links (`app/chat/tools`, `app/chat/media`)

- Pictures: no copy or paging in the viewer; EXIF rotation is not applied. Save writes to Downloads: there is no save dialog.
- A live message's picture over 256 KB shows only once the message is read again (`cn.client.attachments.pictures` is not called). In a trial, one first load failed for an unknown reason; opening the viewer now retries.
- Links: no link menu, `tel:` or in-app preview.
- The state of a card's delivery is found again in all the rows at each draw.
